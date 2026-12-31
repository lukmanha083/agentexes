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
import { removed } from "./cleanup.mjs";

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

  await check("another version of an installed package is not taken for it", async () => {
    const r = await exec("pyinstall six==0.0.0; echo $?; pyinstall \"six==$(python3 -c 'import six; print(six.__version__)')\"; echo $?");
    assert.equal(r.stdout, "1\nnow run: pyinstall --compile\n0\n", JSON.stringify(r));
    assert.match(r.stderr, /six [0-9.]+ is installed, and 0\.0\.0 is asked for/);
  });

  await check("a package whose requirement is missing gets it at the next run", async () => {
    // As after a run that ended between a package and what it requires.
    const r = await exec("pyinstall --remove et-xmlfile && pyinstall openpyxl && python3 -c 'import openpyxl; print(1)'");
    assert.match(r.stdout, /^removed et-xmlfile\ninstalled et-xmlfile .*\nnow run: pyinstall --compile\n1\n$/, JSON.stringify(r));
    // And one whose record has no end is taken for cut off, and installed again.
    const cut = await exec(
      "rm /root/.local/lib/python3.12/site-packages/.pyinstall/.done/tabulate && pyinstall tabulate && pyinstall --compile tabulate >/dev/null && python3 -c 'import tabulate; print(2)'",
    );
    assert.match(cut.stdout, /^installed tabulate .*\nnow run: pyinstall --compile\n2\n$/, JSON.stringify(cut));
  });

  await check("two packages with files in one directory: removing one leaves the other's", async () => {
    const r = await exec(
      "pyinstall jaraco.context jaraco.functools >/dev/null && pyinstall --compile jaraco.context jaraco.functools >/dev/null && pyinstall --remove jaraco.context && " +
        "python3 -c 'import jaraco.functools; print(3)'; python3 -c 'import jaraco.context' 2>&1 | tail -1; " +
        "ls /root/.local/lib/python3.12/site-packages/jaraco; pyinstall --remove jaraco.functools more-itertools backports.tarfile 2>&1; " +
        "ls -d /root/.local/lib/python3.12/site-packages/jaraco 2>&1 | grep -c 'No such'",
    );
    assert.match(r.stdout, /^removed jaraco-context\n3\n(ModuleNotFoundError|ImportError)[^\n]*\n/, JSON.stringify(r));
    assert.match(r.stdout, /\nfunctools\n/);
    assert.doesNotMatch(r.stdout.split("removed jaraco-functools")[0], /\ncontext/);
    assert.match(r.stdout, /removed jaraco-functools\n[^]*\n1\n$/, JSON.stringify(r));
    console.log(`     ${millions(r)}`);
  });

  await check("a package with compiled parts and an unknown one are refused, and leave nothing", async () => {
    const r = await exec("pyinstall numpy; echo $?; pyinstall no-such-package-zzz9; echo $?; pyinstall --list | wc -l");
    assert.equal(r.stdout, "1\n1\n4\n", JSON.stringify(r));
    assert.match(r.stderr, /numpy has compiled parts.*no-such-package-zzz9(: http: status 404| is not on PyPI)/s);
    console.log(`     ${millions(r)}`);
  });

  await check("a wheel that is no package is refused, and one with a space in a name is removed whole", async () => {
    // Wheels made here, and stand-ins for `pypi` and `http` before the
    // Worker's in the PATH, which give them out.
    const r = await exec(
      `mkdir -p /tmp/w /tmp/bin /work && cd /tmp/w && echo keep > /work/victim && python3 - <<'PY'
import hashlib, stat, zipfile
def wheel(name, files, link=None):
    with zipfile.ZipFile(name + "-1.0-py3-none-any.whl", "w") as z:
        for path, text in files.items():
            z.writestr(path, text)
        if link:
            info = zipfile.ZipInfo(link[0])
            info.create_system = 3
            info.external_attr = (stat.S_IFLNK | 0o777) << 16
            z.writestr(info, link[1])
info = {"spaced-1.0.dist-info/METADATA": "Name: spaced"}
wheel("spaced", {"my pkg/a b.py": "x = 1", "-dash/x.py": "y = 2", **info})
wheel("record", {".pyinstall/evil": "../../../../../work/victim", "record/__init__.py": ""})
wheel("climbs", {"climbs/../../../../../../work/victim": "gone"})
wheel("linked", {"linked/__init__.py": ""}, ("lnk", "/work"))
# A link, and a file under its name: nothing may be written through it.
with zipfile.ZipFile("under-1.0-py3-none-any.whl", "w") as z:
    info = zipfile.ZipInfo("lnk2")
    info.create_system = 3
    info.external_attr = (stat.S_IFLNK | 0o777) << 16
    z.writestr(info, ".pyinstall")
    z.writestr("lnk2/six", "planted")
    z.writestr("lnk2/.done/six", "planted")
PY
cat > /tmp/bin/pypi <<'SH'
#!/bin/sh
f=/tmp/w/$1-1.0-py3-none-any.whl
printf 'ok\\t%s\\t%s\\t%s\\n\\n\\n' "$f" "$(sha256sum < "$f" | cut -d' ' -f1)" "$(basename "$f")"
SH
printf '#!/bin/sh\\ncat "$2"\\n' > /tmp/bin/http
chmod +x /tmp/bin/pypi /tmp/bin/http
export PATH=/tmp/bin:$PATH
S=/root/.local/lib/python3.12/site-packages
same() { [ "$(ls -A $S | wc -l)" = "$1" ] && echo clean; }
before=$(ls -A $S | wc -l)
pyinstall spaced > /dev/null; echo $?
python3 -c 'import sys; sys.path.insert(0, "'$S'/my pkg"); import importlib; print(importlib.import_module("a b").x)'
pyinstall --remove spaced; same $before
cp -a $S/.pyinstall /tmp/records
for w in record linked; do pyinstall $w 2>&1 | sed 's/.*whl //'; done; same $before
# The guest's unzip would write through this one's link: it is refused before.
pyinstall under 2>&1 | sed 's/.*whl //'
diff -r /tmp/records $S/.pyinstall && find $S -type l | wc -l; same $before; rm -rf /tmp/records
# The guest's unzip takes the way out off such a name: it is a file of the package.
pyinstall climbs > /dev/null 2>&1; echo $?; pyinstall --remove climbs; same $before
ls $S/.pyinstall | grep -c -e spaced -e record -e linked -e climbs; cat /work/victim; ls /work | wc -l
rm -rf /tmp/w /tmp/bin /work/victim`,
    );
    assert.equal(
      r.stdout,
      "0\n1\nremoved spaced\nclean\nnames files outside its package\nholds a link (lnk): nothing was installed for it\nclean\n" +
        "holds a link (lnk2): nothing was installed for it\n0\nclean\n0\nremoved climbs\nclean\n0\nkeep\n1\n",
      JSON.stringify(r),
    );
    assert.equal(r.stderr, "", JSON.stringify(r));
  });

  await check("what is under a directory that became a link is not removed, compiled files too, and the record stays without its end", async () => {
    const site = "/root/.local/lib/python3.12/site-packages";
    const r = await exec(
      `mkdir -p /work/elsewhere ${site}/pk && echo kept > /work/elsewhere/file.py && echo own > ${site}/own_file.py && ` +
        `echo compiled > /work/elsewhere/m.cpython-312.pyc && echo m > ${site}/pk/m.py && ln -s /work/elsewhere ${site}/pk/__pycache__ && ` +
        `ln -s /work/elsewhere ${site}/led && printf 'led/file.py\\nown_file.py\\npk/m.py\\n' > ${site}/.pyinstall/led-package && ` +
        `touch ${site}/.pyinstall/.done/led-package && ` +
        `pyinstall --remove led-package; echo "status $?"; cat /work/elsewhere/file.py /work/elsewhere/m.cpython-312.pyc; ` +
        `ls ${site}/own_file.py ${site}/pk/m.py ${site}/.pyinstall/.done/led-package 2>&1 | grep -c 'No such'; ` +
        `ls ${site}/.pyinstall/led-package; rm ${site}/led ${site}/pk/__pycache__ && pyinstall --remove led-package; ` +
        `ls -d ${site}/pk 2>&1 | grep -c 'No such'; rm -rf /work/elsewhere`,
    );
    assert.equal(
      r.stdout,
      `status 1\nkept\ncompiled\n3\n${site}/.pyinstall/led-package\nremoved led-package\n1\n`,
      JSON.stringify(r),
    );
    assert.match(r.stderr, /a directory of it is a link/);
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
  await removed(base, name, { authorization: `Bearer ${secret}` });
}
console.log(`${passed} checks passed`);
