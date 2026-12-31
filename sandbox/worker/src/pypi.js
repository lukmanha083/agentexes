// The guest's command `pypi`: finds on PyPI the file of a package written in
// Python only, for the guest script worker/guest/pyinstall (specification
// §5.12). PyPI's answer for a project lists every release and is megabytes
// (3.8 MB for numpy); taking it apart in the guest costs hundreds of millions
// of instructions, and here nothing. The request goes through `request` of
// http.js like every request of a guest: pypi.org must be an allowed host,
// and it counts among the command's requests.
//
//   pypi NAME[==VERSION]
//
// prints three lines and exits with 0:
//   ok <tab> address of the wheel <tab> its SHA-256 <tab> its file name
//                    or `compiled` (only wheels with compiled parts), or
//                    `python` <tab> the Python it requires (a wheel for
//                    another Python than the image's), or `none` (no wheel);
//   the packages it requires, separated by spaces;
//   the packages whose condition was not understood, which are not required.
// It exits with 1 when PyPI does not have the package or cannot be asked,
// and with 2 when it was called wrongly.

import { request } from "./http.js";

const USAGE = "usage: pypi NAME[==VERSION]\n";

// What a requirement's condition is compared with: the Python of the image.
const ENVIRONMENT = {
  python_version: "3.12",
  python_full_version: "3.12.16",
  sys_platform: "linux",
  platform_system: "Linux",
  os_name: "posix",
  implementation_name: "cpython",
  platform_python_implementation: "CPython",
  platform_machine: "riscv64",
  extra: "",
};

const VERSION = /^\d+(\.\d+)*$/;

// Compares two versions of digits and dots: negative, zero or positive.
function order(a, b) {
  const x = a.split(".").map(Number);
  const y = b.split(".").map(Number);
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
}

function compare(left, op, right) {
  if (op === "in") return right.includes(left);
  if (op === "not in") return !right.includes(left);
  const wild = right.endsWith(".*") && (op === "==" || op === "!=");
  const r = wild ? right.slice(0, -2) : right;
  if (!VERSION.test(left) || !VERSION.test(r)) {
    if (op === "==" || op === "===") return left === right;
    if (op === "!=") return left !== right;
    throw new Error("not compared");
  }
  if (wild) {
    const same = order(left.split(".").slice(0, r.split(".").length).join("."), r) === 0;
    return op === "==" ? same : !same;
  }
  const d = order(left, r);
  if (op === "~=") {
    const parts = r.split(".");
    if (parts.length < 2) throw new Error("not compared");
    return d >= 0 && order(left.split(".").slice(0, parts.length - 1).join("."), parts.slice(0, -1).join(".")) === 0;
  }
  return { "==": d === 0, "===": d === 0, "!=": d !== 0, "<": d < 0, "<=": d <= 0, ">": d > 0, ">=": d >= 0 }[op];
}

// Whether a condition of a requirement (PEP 508: `python_version < "3.11"
// and sys_platform != "win32"`) holds in the image. It throws on what it
// does not understand.
export function holds(marker) {
  const tokens = marker.match(/"[^"]*"|'[^']*'|\(|\)|===|[<>=!~]=|[<>]|[A-Za-z_][A-Za-z0-9_.]*|\S/g) ?? [];
  let at = 0;
  const value = () => {
    const t = tokens[at++];
    if (t === undefined) throw new Error("ends early");
    if (t[0] === '"' || t[0] === "'") return t.slice(1, -1);
    if (!Object.hasOwn(ENVIRONMENT, t)) throw new Error(`unknown: ${t}`);
    return ENVIRONMENT[t];
  };
  const factor = () => {
    if (tokens[at] === "(") {
      at += 1;
      const inner = either();
      if (tokens[at++] !== ")") throw new Error("no closing bracket");
      return inner;
    }
    const left = value();
    let op = tokens[at++];
    if (op === "not" && tokens[at] === "in") {
      at += 1;
      op = "not in";
    }
    if (!["==", "===", "!=", "<", "<=", ">", ">=", "~=", "in", "not in"].includes(op)) throw new Error(`unknown: ${op}`);
    return compare(left, op, value());
  };
  const both = () => {
    let result = factor();
    while (tokens[at] === "and") {
      at += 1;
      const next = factor();
      result = result && next;
    }
    return result;
  };
  const either = () => {
    let result = both();
    while (tokens[at] === "or") {
      at += 1;
      const next = both();
      result = result || next;
    }
    return result;
  };
  const result = either();
  if (at !== tokens.length) throw new Error("more than a condition");
  return result;
}

// Whether the image's Python is one a file says it requires (`Requires-Python`:
// `>=3.8`, `>=3.9,<4`, `~=3.12`, `!=3.0.*`). What says nothing requires
// nothing; it throws on what it does not understand.
export function runs(requires) {
  if (requires === undefined || requires === null || requires === "") return true;
  if (typeof requires !== "string") throw new Error("not a requirement");
  // Every clause is looked at: one that does not hold decides, whatever
  // stands beside it, and only then does one that is not understood count.
  let unknown;
  for (const clause of requires.split(",")) {
    if (clause.trim() === "") continue;
    const [, op, version] = clause.trim().match(/^(===|[<>=!~]=|[<>])\s*([0-9][0-9.]*(?:\.\*)?)$/) ?? [];
    let holds;
    try {
      if (!op) throw new Error(`unknown: ${clause}`);
      holds = compare(ENVIRONMENT.python_full_version, op, version);
    } catch (e) {
      unknown ??= e;
      continue;
    }
    if (!holds) return false;
  }
  if (unknown) throw unknown;
  return true;
}

// The three lines for the metadata PyPI gave (its JSON interface).
export function pick(meta) {
  const wheels = (Array.isArray(meta?.urls) ? meta.urls : []).filter(
    (f) => f?.packagetype === "bdist_wheel" && !f.yanked && typeof f.filename === "string",
  );
  // A wheel in Python only is still for some Pythons and not for others,
  // which its tag does not say: one that says it requires another than the
  // image's is not taken. What it says in a way that is not understood
  // refuses nothing, as before this was looked at.
  let other;
  const fits = (f) => {
    const requires = f.requires_python ?? meta?.info?.requires_python;
    try {
      if (runs(requires)) return true;
    } catch {
      return true;
    }
    other ??= requires.replace(/\s+/g, "");
    return false;
  };
  const pure = wheels.find(
    (f) =>
      /-(py[0-9.]*\.)?py3[0-9.py]*-none-any\.whl$/.test(f.filename) &&
      /^[A-Za-z0-9._+-]+$/.test(f.filename) &&
      typeof f.url === "string" &&
      !/\s/.test(f.url) &&
      /^[0-9a-f]{64}$/.test(f.digests?.sha256 ?? "") &&
      fits(f),
  );
  const needs = [];
  const unclear = [];
  const requires = Array.isArray(meta?.info?.requires_dist) ? meta.info.requires_dist : [];
  for (const line of requires) {
    if (typeof line !== "string") continue;
    const [what, ...rest] = line.split(";");
    const name = what.match(/^\s*([A-Za-z0-9][A-Za-z0-9._-]*)/)?.[1];
    if (!name) continue;
    const marker = rest.join(";").trim();
    let wanted = true;
    if (marker) {
      try {
        wanted = holds(marker);
      } catch {
        unclear.push(name);
        continue;
      }
    }
    if (wanted && !needs.includes(name)) needs.push(name);
  }
  let first;
  if (pure) first = `ok\t${pure.url}\t${pure.digests.sha256}\t${pure.filename}`;
  else if (other !== undefined) first = `python\t${other}`;
  else if (wheels.length) first = "compiled";
  else first = "none";
  return `${first}\n${needs.join(" ")}\n${unclear.join(" ")}\n`;
}

/** Carries out `pypi` for a guest; `state` is the command's, as for `http`. */
export async function pypiCommand(argv, state, doFetch = fetch) {
  if (argv.length !== 2) return [2, "", USAGE];
  const spec = argv[1].match(/^([A-Za-z0-9]([A-Za-z0-9._-]{0,98}[A-Za-z0-9])?)(==([A-Za-z0-9][A-Za-z0-9._+!-]{0,62}))?$/);
  if (!spec) return [2, "", USAGE];
  const [, name, , , version] = spec;
  const url = `https://pypi.org/pypi/${name}/${version ? `${encodeURIComponent(version)}/` : ""}json`;
  const r = await request({ method: "GET", url, headers: [["accept", "application/json"]], body: undefined }, state, doFetch);
  if (r.error) return [1, "", `pypi: ${r.error}\n`];
  if (r.response.status === 404) return [1, "", `pypi: ${argv[1]} is not on PyPI\n`];
  if (r.response.status !== 200) return [1, "", `pypi: status ${r.response.status}\n`];
  let meta;
  try {
    meta = JSON.parse(new TextDecoder().decode(r.body));
  } catch {
    return [1, "", "pypi: the answer was not understood\n"];
  }
  return [0, pick(meta), ""];
}
