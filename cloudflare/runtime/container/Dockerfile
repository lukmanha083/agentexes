# The Container of the tests of `container.request` (contract 09 §4.6;
# docs/ravm/platform.md §31): a server of HTTP that says what it was
# asked, counts, waits and computes. A deployment with work of its own
# for a Container puts its image here.
FROM node:22-alpine
WORKDIR /app
COPY server.mjs .
USER node
EXPOSE 8080
CMD ["node", "server.mjs"]
