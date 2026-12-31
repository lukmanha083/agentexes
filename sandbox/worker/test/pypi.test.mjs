// Tests of pypi.js, the guest's `pypi` command, with a stand-in for `fetch`.
// Run: node --test worker/test/*.test.mjs

import assert from "node:assert/strict";
import { test } from "node:test";
import { holds, pick, pypiCommand, runs } from "../src/pypi.js";

const SUM = "a".repeat(64);
const wheel = (filename, more = {}) => ({
  packagetype: "bdist_wheel",
  filename,
  url: `https://files.pythonhosted.org/packages/${filename}`,
  digests: { sha256: SUM },
  ...more,
});
const state = (more = {}) => ({ hosts: ["pypi.org"], secrets: {}, allowWrites: false, used: 0, ...more });
const answers = (routes) => async (url) => {
  if (!(url in routes)) return new Response("Not Found", { status: 404 });
  return typeof routes[url] === "string" ? new Response(routes[url]) : new Response(JSON.stringify(routes[url]));
};

test("a condition is decided for the Python of the image", () => {
  assert.equal(holds('python_version < "3.11"'), false);
  assert.equal(holds('python_version >= "3.8"'), true);
  assert.equal(holds('python_version >= "3.10" and python_version < "3.13"'), true);
  assert.equal(holds('python_full_version < "3.12.4"'), false);
  assert.equal(holds('python_version == "3.*"'), true);
  assert.equal(holds('python_version ~= "3.9"'), true);
  assert.equal(holds('sys_platform == "win32"'), false);
  assert.equal(holds("platform_system != 'Windows' and (os_name == 'nt' or os_name == 'posix')"), true);
  assert.equal(holds('extra == "socks"'), false);
  assert.equal(holds('"linux" in sys_platform'), true);
  assert.equal(holds('sys_platform not in "win32 darwin"'), true);
  assert.equal(holds('platform_python_implementation == "PyPy" or extra == "x" and python_version > "3"'), false);
});

test("a condition that is not understood is not decided", () => {
  for (const marker of ['platform_release >= "5"', 'python_version <', 'python_version < "3.11" sys_platform', '(os_name == "posix"', 'os_name < "posix"', "os_name"]) {
    assert.throws(() => holds(marker), marker);
  }
});

test("the wheel for any machine is picked, with what it requires", () => {
  const meta = {
    info: {
      requires_dist: [
        "et-xmlfile",
        "idna<4,>=2.5",
        "idna (>=2)",
        'tzdata; sys_platform == "win32"',
        'typing_extensions>=4; python_version < "3.11"',
        'tomli ; python_version >= "3.8"',
        'PySocks!=1.5.7 ; extra == "socks"',
        'odd; platform_release > "5"',
        "pkg[extra1,extra2]>=1",
        7,
      ],
    },
    urls: [
      { packagetype: "sdist", filename: "p-1.0.tar.gz" },
      wheel("p-1.0-cp312-cp312-musllinux_1_2_riscv64.whl"),
      wheel("p-1.0-py2-none-any.whl"),
      wheel("p-1.0-py3-none-any.whl", { yanked: true }),
      wheel("p-1.0-py2.py3-none-any.whl"),
    ],
  };
  assert.equal(
    pick(meta),
    `ok\thttps://files.pythonhosted.org/packages/p-1.0-py2.py3-none-any.whl\t${SUM}\tp-1.0-py2.py3-none-any.whl\net-xmlfile idna tomli pkg\nodd\n`,
  );
});

test("only compiled wheels, no wheel, and an answer of another shape", () => {
  assert.equal(pick({ info: {}, urls: [wheel("numpy-2.2-cp312-cp312-manylinux_2_28_x86_64.whl")] }), "compiled\n\n\n");
  assert.equal(pick({ info: { requires_dist: null }, urls: [{ packagetype: "sdist", filename: "x.tar.gz" }] }), "none\n\n\n");
  assert.equal(pick({}), "none\n\n\n");
  assert.equal(pick(null), "none\n\n\n");
  assert.equal(pick({ urls: [wheel("p-1-py3-none-any.whl", { digests: { sha256: "x" } })] }), "compiled\n\n\n");
  assert.equal(pick({ urls: [wheel("p 1\t-py3-none-any.whl")] }), "compiled\n\n\n");
});

test("the command asks PyPI for a project or one version of it", async () => {
  const doFetch = answers({
    "https://pypi.org/pypi/six/json": { info: {}, urls: [wheel("six-1.17.0-py2.py3-none-any.whl")] },
    "https://pypi.org/pypi/six/1.16.0/json": { info: {}, urls: [wheel("six-1.16.0-py2.py3-none-any.whl")] },
    "https://pypi.org/pypi/broken/json": "<html>",
  });
  const s = state();
  let [code, out, err] = await pypiCommand(["pypi", "six"], s, doFetch);
  assert.deepEqual([code, err], [0, ""]);
  assert.match(out, /^ok\t.*six-1\.17\.0-py2\.py3-none-any\.whl\n\n\n$/);
  [code, out] = await pypiCommand(["pypi", "six==1.16.0"], s, doFetch);
  assert.match(out, /six-1\.16\.0/);
  assert.equal(s.used, 2);
  assert.deepEqual(await pypiCommand(["pypi", "nothing-here"], s, doFetch), [1, "", "pypi: nothing-here is not on PyPI\n"]);
  assert.deepEqual(await pypiCommand(["pypi", "broken"], s, doFetch), [1, "", "pypi: the answer was not understood\n"]);
});

test("the command refuses a name that is not one, and a deployment without PyPI", async () => {
  const never = async () => {
    throw new Error("asked");
  };
  for (const argv of [["pypi"], ["pypi", "a", "b"], ["pypi", "../x"], ["pypi", "a/b"], ["pypi", "-x"], ["pypi", "a==../b"], ["pypi", "a?b"]]) {
    assert.equal((await pypiCommand(argv, state(), never))[0], 2, argv.join(" "));
  }
  const [code, , err] = await pypiCommand(["pypi", "six"], state({ hosts: ["api.example.com"] }), never);
  assert.deepEqual([code, err], [1, "pypi: pypi.org is not an allowed host\n"]);
  assert.equal((await pypiCommand(["pypi", "six"], state({ hosts: [] }), never))[0], 1);
});

test("a wheel is taken only for the Python of the image", () => {
  for (const requires of [undefined, null, "", ">=3.8", ">=3.8,", ">=3.9,<4", ">= 3.12", "~=3.12", "!=3.0.*,>=3", "==3.12.*", "<3.13"]) {
    assert.equal(runs(requires), true, String(requires));
  }
  // A clause that does not hold decides, also beside one that is not understood.
  for (const requires of [">=3.13", "<3.12", "==3.11.*", "~=3.11.0", ">=2.7,<3", ">=3.8.0rc1,>=3.13", ">=3.13,>=3.8.0rc1"]) {
    assert.equal(runs(requires), false, requires);
  }
  for (const requires of ["3.12", ">=3.8 or <2", ">=3.8rc1", 7]) assert.throws(() => runs(requires), undefined, String(requires));

  const any = "p-2.0-py3-none-any.whl";
  assert.equal(pick({ info: { requires_python: ">=3.13" }, urls: [wheel(any)] }), "python\t>=3.13\n\n\n");
  // What the file says of itself counts before what the release says.
  assert.equal(pick({ info: { requires_python: ">=3.8" }, urls: [wheel(any, { requires_python: ">= 3.13, <4" })] }), "python\t>=3.13,<4\n\n\n");
  assert.match(pick({ info: { requires_python: ">=3.13" }, urls: [wheel(any, { requires_python: ">=3.8" })] }), /^ok\t/);
  // What is not understood refuses nothing.
  for (const requires of ["whatever", ">=3.8.0rc1", ">=3.6.*"]) assert.match(pick({ urls: [wheel(any, { requires_python: requires })] }), /^ok\t/, requires);
  // Of several, the one that runs here.
  assert.match(pick({ urls: [wheel(any, { requires_python: ">=3.13" }), wheel("p-2.0-py2.py3-none-any.whl", { requires_python: ">=3.6" })] }), /^ok\t\S+py2\.py3-none-any\.whl\t/);
});
