// Smoke test of the guest's `http` command (contract 02; specification
// §5.11) against real places: the JSON interface of PyPI, which needs no
// key, and, for requests that change something, httpbin.org, which answers
// with what it was sent.
// Run: cd worker && wrangler dev --local --port 8799 \
//        --var "ALLOWED_HOSTS:pypi.org,files.pythonhosted.org,httpbin.org"
//      node worker/smoke/http.mjs http://localhost:8799
// Without pypi.org among the allowed hosts it checks only that everything
// is refused; without httpbin.org it skips the requests that change.
// The Worker's token is read from worker/.dev.vars.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { removed } from "./cleanup.mjs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/http.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `http-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);

async function exec(cmd, more = {}) {
  const response = await fetch(`${base}/${box}/exec`, {
    method: "POST",
    headers: { authorization: `Bearer ${secret}`, "content-type": "application/json" },
    body: JSON.stringify({ cmd, ...more }),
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
const allows = async (host) => !/not an allowed host|allows no hosts/.test((await exec(`http https://${host}/`)).stderr);

await check("what is not allowed is refused, and says why", async () => {
  const r = await exec(
    "http https://not-allowed.example.com/; echo $?; http http://pypi.org/; echo $?; http https://127.0.0.1/; echo $?; http; echo $?",
  );
  assert.equal(r.stdout, "1\n1\n1\n2\n", JSON.stringify(r));
  assert.match(r.stderr, /not an allowed host|allows no hosts/);
});

if (!(await allows("pypi.org"))) {
  console.log("skip the requests: pypi.org is not among ALLOWED_HOSTS; see the top of this file");
} else {
  await check("a JSON interface is read and taken apart with jq", async () => {
    const r = await exec(`http https://pypi.org/pypi/six/json | jq -r '.info.name, (.urls | length > 0)'`);
    assert.equal(r.stdout, "six\ntrue\n", JSON.stringify(r));
  });

  await check("the status and headers are shown when asked; a missing page exits with 22 and prints its body", async () => {
    const shown = await exec("http get https://pypi.org/pypi/six/json -i | grep -i -m1 -B40 ^content-type");
    assert.match(shown.stdout, /^HTTP 200\n/);
    assert.match(shown.stdout, /content-type: application\/json/);
    const r = await exec("http https://pypi.org/pypi/no-such-package-zzz9/json; echo \" exit $?\"");
    assert.match(r.stdout, /Not Found.* exit 22\n$/s, JSON.stringify(r));
    assert.equal(r.stderr, "http: status 404\n");
  });

  await check("a Python script calls it and reads the answer", async () => {
    const script =
      "import json, subprocess\n" +
      'r = subprocess.run(["http", "https://pypi.org/pypi/six/json"], capture_output=True)\n' +
      'print(r.returncode, json.loads(r.stdout)["info"]["name"])\n';
    const r = await exec(`cat > /work/api.py <<'PY'\n${script}PY\npython3 /work/api.py`);
    assert.equal(r.stdout, "0 six\n", JSON.stringify(r));
  });

  await check("a loop that reads its input is not emptied by the command", async () => {
    const r = await exec(`printf 'six\\nidna\\n' | while read p; do http https://pypi.org/pypi/$p/json | jq -r .info.name; done`);
    assert.equal(r.stdout, "six\nidna\n", JSON.stringify(r));
  });

  await check("a change is refused unless the request allows writes", async () => {
    const r = await exec(`http post https://pypi.org/ -j '{"a":1}'; echo $?`);
    assert.equal(r.stdout, "1\n");
    assert.match(r.stderr, /allowWrites/);
  });

  if (await allows("files.pythonhosted.org")) {
    await check("a file is fetched whole: a wheel with the checksum PyPI states, unpacked and imported", async () => {
      const r = await exec(
        `cd /tmp && http https://pypi.org/pypi/six/json | jq -r '[.urls[] | select(.filename | endswith("none-any.whl"))][0] | .url + " " + .digests.sha256' > w && read url sum < w && http "$url" > six.whl && echo "$sum  six.whl" | sha256sum -c - && D=/root/.local/lib/python3.12/site-packages && mkdir -p $D && unzip -q -o six.whl -d $D && python3 -c 'import six; print(six.__version__ > "1")'`,
      );
      assert.equal(r.stdout, "six.whl: OK\nTrue\n", JSON.stringify(r));
    });
  } else console.log("skip the download: files.pythonhosted.org is not among ALLOWED_HOSTS");

  if (await allows("httpbin.org")) {
    await check("with writes allowed a body is sent, and the caller's header for the host goes with it", async () => {
      const more = { allowWrites: true, http: { headers: { "httpbin.org": { "X-Api-Key": "from-the-caller" } } } };
      const r = await exec(
        `http post https://httpbin.org/post -j '{"a":1}' -H 'X-Api-Key: from-the-guest' | jq -c '[.json, .headers["X-Api-Key"], .headers["Content-Type"]]'; printf raw | http-body put https://httpbin.org/put | jq -c .data`,
        more,
      );
      assert.equal(r.stdout, '[{"a":1},"from-the-caller","application/json"]\n"raw"\n', JSON.stringify(r));
      // The header was of that request only.
      const next = await exec(`http https://httpbin.org/headers | jq -r '.headers["X-Api-Key"]'`);
      assert.equal(next.stdout, "null\n", JSON.stringify(next));
    });
  } else console.log("skip the requests that change: httpbin.org is not among ALLOWED_HOSTS");
}

// What this test made is deleted (specification §5.13); a failed test leaves
// it to be looked at.
for (const name of [box]) {
  await removed(base, name, { authorization: `Bearer ${secret}` });
}
console.log(`${passed} checks passed`);
