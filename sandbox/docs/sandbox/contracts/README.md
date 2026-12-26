# Sandbox contracts

These documents fix the exact behaviour of work that is planned but not built, in the manner of `docs/ravm/contracts/` in agentexes. `../specification.md` says what the sandbox is and why; a contract says precisely what a part must do, so that it can be reviewed before code is written. Where a contract is more detailed than the specification, the contract wins once it is merged; where they disagree, that is a defect to fix in the same change.

| # | Document | Fixes | Status |
|---|---|---|---|
| 01 | [Images](01-images.md) | What an image is and how it is identified; file content that is fetched from the bucket when first used; the memory budget of a sandbox; how a sandbox moves to a new image; when work belongs in a Container instead | Draft. Steps I0, I1 and I2a (the image in the bucket, with Python) are built; I2 to I5 are for review |
| 02 | [Requests to other systems](02-http.md) | The guest's command `http`: which hosts it may reach, what needs `allowWrites`, how a caller's key is sent and kept from the guest, the limits | Built and deployed (steps H0 to H2); the restart of an object by a request after computation is made harmless (H3), deployed |
| 03 | [Files kept outside the sandbox](03-store.md) | The store: objects in the bucket under a sandbox's name, the guest's commands `store` and `store-put`, reading in ranges, and the bounds on what is kept and on what one command reads | Built, measured on Cloudflare and deployed on 17 December 2026 (steps S0 to S2); a bound for a whole deployment is open (S3) |
| 04 | [Reports in Word and PowerPoint](04-reports.md) | Pictures, charts, styled tables, captions, a table of contents, headers and footers in `md2docx`, and pictures and charts in `md2pptx`: the Markdown that asks for them, what is written into the file, the limits, the steps R1 to R9 | Steps R1 to R7 built on 20 December 2026 (in `md2docx`: pictures, charts with a workbook of their figures, captions, the look of tables, a list of headings, header, footer and page; in `md2pptx`: pictures and charts); R3 waits for its check in Word; R8 and R9 are not |

## Conventions

- **Must**, **must not** and **may** are requirements on an implementation.
- **Measured** marks a number taken from a run, with its date; **Verify** a fact that must be checked before the step that depends on it; **Open** a decision still to be made.
- Sizes are in bytes unless stated; MiB is 2^20 bytes. Integers in layouts are little-endian.
- A step is done when its "Done when" list is true, each item shown by a test or a measurement that is named there.
