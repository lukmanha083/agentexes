// Smoke test of the programs in the Worker's image (scripts/fetch-packages.sh):
// bash, jq and git, run as an agent would, on a running sandbox.
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/packages.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. Each run uses a sandbox
// of its own and leaves no checkpoint behind.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { removed } from "./cleanup.mjs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/packages.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `packages-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);

async function send(method, action, body) {
  const response = await fetch(`${base}/${box}/${action}`, {
    method,
    headers: { authorization: `Bearer ${secret}`, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return { ...(await response.json()), http: response.status };
}
// Runs a command that must succeed, and returns its answer.
async function run(cmd, more = {}) {
  const r = await send("POST", "exec", { cmd, ...more });
  assert.deepEqual([r.http, r.status, r.code, r.stderr], [200, "exited", 0, ""], `${cmd}: ${JSON.stringify(r)}`);
  return r;
}
const sh = async (cmd, more) => (await run(cmd, more)).stdout;

let passed = 0;
async function check(name, work) {
  const note = await work();
  passed += 1;
  console.log(`ok   ${name}${note ? ` (${note})` : ""}`);
}
const millions = (r) => `${Math.round(r.instructions / 1e6)} million instructions`;

await check("bash runs a script with arrays, functions and process substitution", async () => {
  const script = [
    "set -euo pipefail",
    "declare -A count",
    'words=(pear apple pear fig apple pear)',
    'for w in "${words[@]}"; do count[$w]=$(( ${count[$w]:-0} + 1 )); done',
    'report() { for w in "${!count[@]}"; do echo "$w ${count[$w]}"; done | sort; }',
    "report",
    'diff <(echo a; echo b) <(echo a; echo c) | grep -c "^[-+][a-z]" || true',
    'echo "bash ${BASH_VERSINFO[0]}"',
  ].join("\n");
  const r = await run("cat > /work/count.sh && bash /work/count.sh", { stdin: script });
  assert.equal(r.stdout, "apple 2\nfig 1\npear 3\n2\nbash 5\n");
  return millions(r);
});

await check("jq reads, filters and builds JSON", async () => {
  const data = JSON.stringify({
    issues: [
      { number: 1, state: "open", labels: ["bug"], title: "Crash on start" },
      { number: 2, state: "closed", labels: [], title: "Typo" },
      { number: 3, state: "open", labels: ["bug", "ui"], title: "Wrong colour" },
    ],
  });
  const r = await run(
    `cat > /work/issues.json && jq -c '[.issues[] | select(.state == "open") | {n: .number, bug: (.labels | index("bug") != null)}]' /work/issues.json && ` +
      `jq -r '.issues | map(.title) | join("; ")' /work/issues.json && jq '.issues | length' /work/issues.json`,
    { stdin: data },
  );
  assert.equal(r.stdout, '[{"n":1,"bug":true},{"n":3,"bug":true}]\nCrash on start; Typo; Wrong colour\n3\n');
  return millions(r);
});

await check("git keeps a history: commits, a branch, a merge, a diff", async () => {
  const r = await run(
    "cd /work && git init -q repo && cd repo && " +
      "echo 'line 1' > notes.txt && git add notes.txt && git commit -q -m 'first' && " +
      "git checkout -q -b feature && echo 'line 2' >> notes.txt && git commit -q -am 'second' && " +
      "git checkout -q main && echo 'other' > other.txt && git add other.txt && git commit -q -m 'third' && " +
      "git merge -q --no-edit feature && " +
      "git log --format='%s' | sort && git diff --stat HEAD~1 HEAD | tail -1 && " +
      "git branch --show-current && git status --short | wc -l && git log -1 --format='%an <%ae>' && cat notes.txt",
  );
  const lines = r.stdout.split("\n");
  assert.deepEqual(lines.slice(0, 4), ["Merge branch 'feature'", "first", "second", "third"]);
  assert.match(lines[4], /1 file changed, 1 insertion/);
  assert.deepEqual(lines.slice(5), ["main", "0", "agent <agent@sandbox.invalid>", "line 1", "line 2", ""]);
  return millions(r);
});

await check("the repository is there in the next command, and after a checkpoint is restored", async () => {
  assert.equal(await sh("cd /work/repo && git log --oneline | wc -l && git fsck --no-progress 2>&1 | wc -l"), "4\n0\n");
  const made = await send("POST", "checkpoint", { name: "with history" });
  assert.equal(made.http, 200, JSON.stringify(made));
  await sh("cd /work/repo && git reset -q --hard HEAD~2 && git log --oneline | wc -l && rm -rf /work/repo/.git/refs");
  const restored = await send("POST", "restore", { id: made.checkpoint.id });
  assert.equal(restored.http, 200, JSON.stringify(restored));
  assert.equal(
    await sh("cd /work/repo && git log --oneline | wc -l && git fsck --no-progress 2>&1 | wc -l && git status --short | wc -l"),
    "4\n0\n0\n",
  );
  // An old version of a file, from the checkpoint and from git.
  assert.equal(
    await sh(`cd /work/repo && git show HEAD~1:notes.txt | wc -l && checkpoint cat ${made.checkpoint.id} /work/repo/notes.txt | wc -l`),
    "1\n2\n",
  );
  assert.equal((await send("DELETE", `checkpoint?id=${made.checkpoint.id}`)).http, 200);
});

await check("the programs work together in a pipe, and what needs a network says so", async () => {
  assert.equal(
    await sh(
      "cd /work/repo && git log --format='{\"subject\":\"%s\"}' | jq -s -c 'map(.subject) | sort | .[0:2]' | bash -c 'read -r line; echo \"got $line\"'",
    ),
    'got ["Merge branch \'feature\'","first"]\n',
  );
  const clone = await send("POST", "exec", { cmd: "cd /work && git clone https://example.com/x.git 2>&1; echo \"exit $?\"" });
  assert.match(clone.stdout, /exit 12[89]\n$/);
});

await check("python runs a script: json, csv, regular expressions, sqlite, and calls git", async () => {
  const script = [
    "import json, csv, io, re, sqlite3, statistics, subprocess, sys, hashlib, pathlib",
    "rows = [{'name': f'user{i}', 'team': 'abc'[i % 3], 'score': (i * 37) % 101} for i in range(300)]",
    "data = json.loads(json.dumps(rows))",
    "db = sqlite3.connect(':memory:')",
    "db.execute('create table t(name, team, score)')",
    "db.executemany('insert into t values(:name, :team, :score)', data)",
    "out = io.StringIO(); w = csv.writer(out)",
    "for team, n, top in db.execute('select team, count(*), max(score) from t group by team order by team'): w.writerow([team, n, top])",
    "print(out.getvalue().strip().replace(chr(13), ''))",
    "print(len(re.findall(r'user\\d*7\\b', json.dumps(rows))), round(statistics.mean(r['score'] for r in data), 2))",
    "print(hashlib.sha256(b'sandbox').hexdigest()[:16], sys.version_info[:2])",
    "pathlib.Path('/work/py.txt').write_text('written by python\\n')",
    "print(subprocess.run(['git', '--version'], capture_output=True, text=True).stdout.split()[0])",
  ].join("\n");
  const r = await run(`cat > /work/task.py <<'PY'\n${script}\nPY\npython3 /work/task.py && cat /work/py.txt`);
  assert.equal(
    r.stdout,
    "a,100,100\nb,100,100\nc,100,100\n30 49.89\nb7ad567477c83756 (3, 12)\ngit\nwritten by python\n",
    JSON.stringify(r),
  );
  console.log(`     ${Math.round(r.instructions / 1e6)} million instructions, ${r.peakMemory >> 20} MiB`);
  // An error in a script is an ordinary failure, with a traceback.
  const bad = await send("POST", "exec", { cmd: "python3 -c 'import json; json.loads(\"{\")'" });
  assert.equal(bad.code, 1);
  assert.match(bad.stderr, /JSONDecodeError/);
  // What is left out says so, and pip is not there.
  const none = await send("POST", "exec", { cmd: "python3 -c 'import ssl'; python3 -m pip --version; echo done" });
  assert.match(none.stderr, /No module named 'ssl'/);
  assert.match(none.stderr, /No module named pip/);
});

// What this test made is deleted (specification §5.13); a failed test leaves
// it to be looked at.
for (const name of [box]) {
  await removed(base, name, { authorization: `Bearer ${secret}` });
}
console.log(`${passed} checks passed`);
