// Backups of checkpoints in object storage (Cloudflare R2).
//
// A checkpoint lives in the database of its sandbox's Durable Object and is
// lost with it. A backup is the same checkpoint as objects in a bucket, where
// it outlives the object and the Worker, and where another sandbox can read
// it. The objects of one backup:
//
//   sandboxes/<sandbox>/<backup>/part-00000 ...   the rows (checkpoints.js)
//   sandboxes/<sandbox>/<backup>/manifest.json    what it is, and its parts
//   images/<sha256>.img                           the base image it needs
//
// The images are kept for more than backups: a sandbox whose rows were made
// with an image the Worker no longer has is moved to the new one, and that
// needs the old image (index.js, `moveRows`).
//
// `<backup>` is a random identifier, not the checkpoint's number: a sandbox
// that lost its database starts numbering at 1 again and must not write over
// what the bucket holds. The manifest is written last, so a backup without
// one was not finished and is not listed. Each part is stored with its
// SHA-256, and what is read back is checked against it.
//
// This file does no I/O of its own: it is given the bucket, so the tests run
// it under Node (worker/test/backups.test.mjs).

import { CheckpointError } from "./checkpoints.js";

const FORMAT = 1;
const SANDBOX = /^[\w-]{1,64}$/;
const BACKUP = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

async function sha256(bytes) {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

// The folder of a backup. Both names come from callers, and neither may
// carry a path of its own.
function folder(sandbox, backup) {
  if (typeof sandbox !== "string" || !SANDBOX.test(sandbox)) {
    throw new CheckpointError("invalid_arguments", '"from" must be the name of a sandbox');
  }
  if (backup === undefined) return `sandboxes/${sandbox}/`;
  if (typeof backup !== "string" || !BACKUP.test(backup)) {
    throw new CheckpointError("invalid_arguments", '"backup" must be the identifier of a backup');
  }
  return `sandboxes/${sandbox}/${backup}/`;
}

// The key of a base image, which is named by its SHA-256.
function imageKey(image) {
  if (typeof image !== "string" || !/^[0-9a-f]{64}$/.test(image)) {
    throw new CheckpointError("invalid_arguments", "the identity of an image is a SHA-256 in hexadecimal");
  }
  return `images/${image}.img`;
}

export class Backups {
  // `bucket` has the methods of an R2 bucket: put, get, head, list, delete.
  constructor({ bucket }) {
    this.bucket = bucket;
  }

  async keys(prefix) {
    const keys = [];
    let cursor;
    do {
      const page = await this.bucket.list({ prefix, cursor });
      for (const object of page.objects) keys.push(object.key);
      cursor = page.truncated ? page.cursor : undefined;
    } while (cursor);
    return keys;
  }

  // Stores the checkpoint `checkpoint` of `sandbox`, whose rows `parts`
  // yields, and the base image `imageBytes` it was made with, unless that is
  // null because the bucket has it. Returns the
  // identifier of the backup. Leaves nothing behind if it fails.
  async upload(sandbox, checkpoint, image, imageBytes, parts) {
    const backup = crypto.randomUUID();
    const prefix = folder(sandbox, backup);
    try {
      if (imageBytes) await this.keepImage(image, imageBytes);
      const listed = [];
      for (const part of parts) {
        const key = `part-${String(listed.length).padStart(5, "0")}`;
        const digest = await sha256(part);
        await this.bucket.put(prefix + key, part, { sha256: digest });
        listed.push({ key, size: part.length, sha256: digest });
      }
      const manifest = {
        format: FORMAT,
        sandbox,
        backup,
        id: checkpoint.id,
        name: checkpoint.name,
        created: checkpoint.created,
        inodes: checkpoint.inodes,
        bytes: checkpoint.bytes,
        image,
        parts: listed,
      };
      await this.bucket.put(`${prefix}manifest.json`, JSON.stringify(manifest));
      return backup;
    } catch (e) {
      await this.remove(sandbox, backup).catch(() => {});
      throw e;
    }
  }

  // Stores the base image `image`, unless the bucket has it.
  async keepImage(image, imageBytes) {
    const key = imageKey(image);
    if (!(await this.bucket.head(key))) await this.bucket.put(key, imageBytes);
  }

  // The bytes of the base image `image`, checked against its name.
  async image(image) {
    const object = await this.bucket.get(imageKey(image));
    const bytes = object ? await object.arrayBuffer() : null;
    if (!bytes || (await sha256(bytes)) !== image) {
      throw new CheckpointError(
        "image_changed",
        "the base image this was made with is not in the bucket, or is not what was stored: it cannot be moved to the present one",
      );
    }
    return bytes;
  }

  // The manifest of a backup, checked.
  async manifest(sandbox, backup) {
    const object = await this.bucket.get(`${folder(sandbox, backup)}manifest.json`);
    if (!object) {
      throw new CheckpointError("no_backup", `sandbox "${sandbox}" has no backup ${backup}`);
    }
    let m;
    try {
      m = JSON.parse(await object.text());
    } catch {
      m = null;
    }
    const ok =
      m !== null &&
      typeof m === "object" &&
      m.format === FORMAT &&
      typeof m.image === "string" &&
      // `upload` writes one part also for a checkpoint without rows.
      Array.isArray(m.parts) &&
      m.parts.length > 0 &&
      m.parts.every(
        (p) => p && /^part-\d{5}$/.test(p.key) && typeof p.sha256 === "string" && Number.isSafeInteger(p.size),
      );
    if (!ok) throw new CheckpointError("invalid_backup", `the manifest of backup ${backup} is not valid`);
    return m;
  }

  // The backups of `sandbox`, oldest first: what a manifest says, without
  // its parts.
  async list(sandbox) {
    const prefix = folder(sandbox);
    const found = [];
    for (const key of await this.keys(prefix)) {
      const match = key.slice(prefix.length).match(/^([^/]+)\/manifest\.json$/);
      if (!match || !BACKUP.test(match[1])) continue;
      try {
        const { parts, format, ...rest } = await this.manifest(sandbox, match[1]);
        found.push({ ...rest, backup: match[1], sandbox });
      } catch (e) {
        // A manifest that cannot be read is not a backup that can be used.
        if (!(e instanceof CheckpointError)) throw e;
      }
    }
    return found.sort((a, b) => (a.created ?? 0) - (b.created ?? 0));
  }

  // The parts of a backup in order, each checked against its SHA-256.
  async *parts(sandbox, manifest) {
    const prefix = folder(sandbox, manifest.backup);
    for (const part of manifest.parts) {
      const object = await this.bucket.get(prefix + part.key);
      const bytes = object ? new Uint8Array(await object.arrayBuffer()) : null;
      if (!bytes || bytes.length !== part.size || (await sha256(bytes)) !== part.sha256) {
        throw new CheckpointError(
          "invalid_backup",
          `${part.key} of backup ${manifest.backup} is missing or is not what was stored`,
        );
      }
      yield bytes;
    }
  }

  // Deletes a backup. The base image stays: other backups may need it.
  // Deletes every backup of `sandbox`, and whatever else lies in its folder.
  // Returns the number of backups there were.
  async removeAll(sandbox) {
    const keys = await this.keys(folder(sandbox));
    // Manifests first, as in `remove`: what is left of a failure is not listed.
    keys.sort((a, b) => b.endsWith("manifest.json") - a.endsWith("manifest.json"));
    for (let i = 0; i < keys.length; i += 500) await this.bucket.delete(keys.slice(i, i + 500));
    return keys.filter((k) => k.endsWith("/manifest.json")).length;
  }

  async remove(sandbox, backup) {
    const keys = await this.keys(folder(sandbox, backup));
    // The manifest first: a backup without one is not listed.
    keys.sort((a, b) => b.endsWith("manifest.json") - a.endsWith("manifest.json"));
    for (let i = 0; i < keys.length; i += 500) await this.bucket.delete(keys.slice(i, i + 500));
  }
}
