#!/bin/sh
# Puts a base image into the bucket of a Worker, where its sandboxes read it:
#
#   worker/put-image.sh <URL of the Worker> [image file]
#
# The image is worker/base.img unless another file is named. The Worker
# stores it under its SHA-256 (images/<SHA-256>.img) and does not write one
# again that is there, so this may be run as often as wanted.
#
# When: after `worker/build.sh` made a new image, for each Worker that is to
# use it, and for a local `wrangler dev` once for each place it keeps its
# state. Put the image before `wrangler deploy` when the Worker already runs
# (any version of it takes any image), so that no sandbox finds its image
# missing; a sandbox without its image answers `image_missing`, status 503.
#
# The token is read from worker/.dev.vars and is not printed.
set -eu
cd "$(dirname "$0")"
URL=${1:?usage: worker/put-image.sh <URL of the Worker> [image file]}
IMAGE=${2:-base.img}
TOKEN=$(sed -n 's/^SANDBOX_TOKEN=//p' .dev.vars)
curl -fsS -X PUT "${URL%/}/image" -H "Authorization: Bearer $TOKEN" \
  -H "content-type: application/octet-stream" --data-binary "@$IMAGE"
echo
