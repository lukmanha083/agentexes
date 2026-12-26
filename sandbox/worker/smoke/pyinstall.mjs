// Smoke test of packages installed on demand (specification §5.12): the
// guest script worker/guest/pyinstall is written into a new sandbox, fetches
// packages from PyPI with the guest's `http` command, and removes them.
// Run: cd worker && wrangler dev --local --port 8799 \
//        --var "ALLOWED_HOSTS:pypi.org,files.pythonhosted.org"
//      node worker/smoke/pyinstall.mjs http://localhost:8799
// Without both hosts allowed it checks only that the script says so.
// The Worker's token is read from worker/.dev.vars.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/pyinstall.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const script = readFileSync(new URL("../guest/pyinstall", import.meta.url), "utf8");
const box = `pyinstall-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);

async function exec(cmd) {
  const response = await fetch(`${base}/${box}/exec`, {
    method: "POST",
    headers: { authorization: `Bearer ${secret}`, "content-type": "application/json" },
    body: JSON.stringify({ cmd }),
  });
  const r = { ...(await response.json()), http: response.status };
  assert.deepEqual([r.http, r.status], [200, "exited"], `${cmd}: ${JSON.stringify(r)}`);
  return r;
}
let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}
const millions = (r) => `${Math.round(r.instructions / 1e6)} million instructions`;

let empty;
await check("the script is written into the sandbox and explains itself", async () => {
  assert.ok(!script.includes("\nPYINSTALL\n"));
  await exec(`cat > /usr/local/bin/pyinstall <<'PYINSTALL'\n${script}PYINSTALL\nchmod +x /usr/local/bin/pyinstall`);
  const r = await exec("pyinstall; echo $?; pyinstall --list; transfer >/dev/null && echo host commands kept");
  assert.equal(r.stdout, "2\nhost commands kept\n", JSON.stringify(r));
  assert.match(r.stderr, /^pyinstall NAME/);
  empty = r.files.used;
});

const probe = await exec("pyinstall six; echo $?");
if (/not an allowed host|allows no hosts/.test(probe.stderr)) {
  assert.match(probe.stdout, /^1\n$/);
  console.log("skip the rest: pypi.org is not among ALLOWED_HOSTS; see the top of this file");
} else {
  await check("a package is fetched, checked, unpacked, compiled and imported", async () => {
    assert.match(probe.stdout, /^installed six \(six-.*-none-any\.whl\)\nnow run: pyinstall --compile\n0\n$/, JSON.stringify(probe));
    const fetched = await exec("pyinstall tabulate");
    assert.match(fetched.stdout, /^installed tabulate /);
    const compiled = await exec("pyinstall --compile");
    assert.equal(compiled.stdout, "compiled six\ncompiled tabulate\n", JSON.stringify(compiled));
    const used = await exec(`python3 -c 'import six, tabulate; print(tabulate.tabulate([[1, six.PY3]], tablefmt="plain"))'`);
    assert.match(used.stdout, /^ *1 +True\n$/, JSON.stringify(used));
    console.log(`     fetch ${millions(fetched)}, compile ${millions(compiled)}, use ${millions(used)}`);
  });

  await check("what a package needs comes with it, once", async () => {
    const r = await exec("pyinstall openpyxl && pyinstall openpyxl et-xmlfile && pyinstall --list | cut -f1");
    assert.match(r.stdout, /^installed openpyxl .*\ninstalled et-xmlfile .*\nnow run: pyinstall --compile\nnow run: pyinstall --compile\n/);
    assert.match(r.stdout, /\net-xmlfile\nopenpyxl\nsix\ntabulate\n$/, JSON.stringify(r));
    console.log(`     ${millions(r)}`);
  });

  await check("a package with compiled parts and an unknown one are refused, and leave nothing", async () => {
    const r = await exec("pyinstall numpy; echo $?; pyinstall no-such-package-zzz9; echo $?; pyinstall --list | wc -l");
    assert.equal(r.stdout, "1\n1\n4\n", JSON.stringify(r));
    assert.match(r.stderr, /numpy has compiled parts.*no-such-package-zzz9(: http: status 404| is not on PyPI)/s);
    console.log(`     ${millions(r)}`);
  });

  await check("removing gives the room back, and the package is gone", async () => {
    const r = await exec(
      "pyinstall --remove openpyxl et-xmlfile tabulate six nothing; pyinstall --list; python3 -c 'import tabulate' 2>&1 | tail -1; rm -rf /tmp/*",
    );
    assert.equal(
      r.stdout,
      "removed openpyxl\nremoved et-xmlfile\nremoved tabulate\nremoved six\nModuleNotFoundError: No module named 'tabulate'\n",
      JSON.stringify(r),
    );
    assert.match(r.stderr, /nothing is not installed/);
    assert.ok(r.files.used - empty < 16384, `left behind: ${r.files.used - empty} bytes`);
  });
}
// What this test made is deleted (specification §5.13); a failed test leaves
// it to be looked at.
for (const name of [box]) {
  await fetch(`${base}/${name}`, { method: "DELETE", headers: { authorization: `Bearer ${secret}` } });
}
console.log(`${passed} checks passed`);
