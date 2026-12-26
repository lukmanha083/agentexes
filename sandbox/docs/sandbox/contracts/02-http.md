# Contract 02: requests to other systems (`http`)

Status: built on 17 December 2026 (`worker/src/http.js`, `worker/test/http.test.mjs`, `worker/smoke/http.mjs`) and deployed the same day with the hosts `pypi.org`, `files.pythonhosted.org` and `httpbin.org`. A request after seconds of computation restarted the object; that is made harmless (step H3), deployed the same day.

## 1. Purpose

A guest program has no sockets (decision S8), so an agent cannot fetch a page of data or ask an interface of another system. The tools (specification §9) cover four providers with fixed calls. This contract adds a general command, `http`, that the Worker carries out for the guest, and fixes what it may reach, what it may send, and what it must never show.

It does not give the guest a network: `pip`, `git clone` and `curl` still do not work. It gives one command that makes one request.

## 2. The commands

```
http [get|head|post|put|patch|delete] URL [-H 'Name: value']... [-d DATA | -j JSON] [-i]
http-body METHOD URL [-H 'Name: value']... [-i] < body
http-get URL
```

1. Without a method, `http` sends GET, or POST when a body is given. `-d` sends its argument as it is; `-j` sends it as `application/json` and **must** refuse an argument that is not JSON, before anything is sent.
2. `http` **must not** read standard input: a loop `while read x; do http …; done < list` keeps its input. `http-body` sends standard input as the body and is a separate command for that reason. `http-get URL` is `http get URL`, kept for what used it.
3. Standard output is the body of the answer, byte for byte. `-i` prints `HTTP <status>`, the headers and an empty line before it.
4. Exit codes: 0 for a status below 400; 22 for 400 and above, with the body still printed and the status on standard error, because the body of an interface's error is what says what was wrong; 1 for a request that was refused or failed; 2 for a wrong use.

## 3. What may be reached

1. The deployment's variable `ALLOWED_HOSTS` lists the hosts, separated by commas: a name (`api.github.com`), every name under a name (`*.example.org`, which is not `example.org` itself), or `*` for every public host. An empty list, the default, allows nothing.
2. An address **must** be `https`, on port 443, without a name or password in it, and its host **must** be a name with a dot in it. A host that is a number (IPv4 or IPv6), or that ends in `localhost`, `local`, `internal`, `lan`, `home`, `corp`, `test`, `invalid` or `onion`, **must** be refused, also under `*`.
3. A redirect **must not** be followed by the platform (`redirect: "manual"`). The command follows at most 5, each checked by rules 1 and 2 as the first address was; a redirect of anything but GET and HEAD is not followed.
4. Every request of a guest **must** go through `request` in `http.js`, which keeps these rules.

**Open** (H1): whether a request may narrow the list (`"http": {"hosts": [...]}`), so that one deployment can serve agents with different rights. Not built; the list is the deployment's.

## 4. What may be sent, and what is kept secret

1. A method other than GET and HEAD changes something elsewhere and **must** be refused unless the request of `exec` has `"allowWrites": true`, as for the tools. Such a command is not run again by the Worker after a restart of the object (specification §7), since the change may have been made.
2. A guest **must not** set the headers `host`, `content-length`, `connection`, `transfer-encoding`, `upgrade`, or any that begins with `cf-` or `x-forwarded-`, or `x-real-ip`.
3. Keys. An interface that needs a key gets it from the caller, not from the guest: the request of `exec` carries `"http": {"headers": {"<host>": {"<name>": "<value>"}}}`. These headers are added to requests to that host alone, replace a header of the same name from the guest, are not sent on to another host by a redirect, live for the one request like `grants`, and **must not** be stored, logged or printed: `-i` leaves out any header of the answer that contains one of the values, and never prints `set-cookie`.
4. What this cannot prevent: a host that answers with what it was sent, in the body, shows the guest the key. The caller sends a key only for a host it trusts with it. A guest may also put a key of its own in `-H`; it is then in the sandbox like any other text there.

## 5. Limits

| Limit | Value | When reached |
|---|---|---|
| Requests of one command of `exec`, redirects counted | 32 | The command `http` fails with exit code 1 |
| An answer's body | 8 MiB | Refused, not cut: exit code 1 and nothing printed |
| A body sent | 1 MiB | Exit code 1, nothing sent |
| Time of one request, redirects included | 20 s | Exit code 1 |

A command's own output is limited as before (1 MiB of standard output of `exec`); a larger answer is written to a file (`http URL > file`) or piped.

Nothing here is billed by the request beyond the Worker's ordinary subrequests, and there is no monthly budget. **Open** (H2): a count of requests a sandbox or a deployment may make in a day.

## 6. What is not solved

- A record of the requests made (the tools have `tool_calls`). **Later.**
- Streaming, WebSockets, any other protocol.
- Cookies between requests: an agent that needs them passes them itself with `-H`.
- `pip`, `git clone` and other programs that make their own connections.

## 7. Steps

| Step | Content | Done when |
|---|---|---|
| H0 | The commands, the rules of §3 and §4, the limits of §5 | Done on 17 December 2026, locally: 12 tests of `http.js` with a stand-in for `fetch`, one for each rule; `worker/smoke/http.mjs` passes 8 checks against PyPI and httpbin.org, a wheel fetched and installed by the guest among them |
| H1 | On Cloudflare | Done on 17 December 2026: the smoke test passes on the deployed Worker (8 checks). The count of resets (specification §5.11) found the object lost nearly every time a command computes for two seconds or more, then makes a request, then stores files: answered by the Worker's second attempt when the command only reads, failed 8 times of 10 when it has `allowWrites` |
| H2 | The hosts of the deployed Worker are chosen | Done: `pypi.org`, `files.pythonhosted.org`, and `httpbin.org` for the smoke test's writes (`worker/wrangler.toml`). Further hosts are the operator's to add |
| H3 | A host command after computation no longer loses a command | Built on 17 December 2026 and measured in a Worker made for the test (specification §5.11): the restart cannot be prevented, and comes once in a sandbox's life; `run` makes it come before the first host command, by a timer and a note in storage, and the Worker runs the command again. 69 of 70 first commands were answered, among them 40 of 40 that changed something elsewhere after computing, which failed 8 times of 10 before. Deployed the same day (version e52132e1): 40 of 40 on the deployed Worker |
