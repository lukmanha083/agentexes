#!/bin/sh
# Fetches the programs the Worker's image holds besides BusyBox: bash, jq, git
# and Python 3.12, from Alpine's RISC-V 64 packages, each checked against a pinned
# SHA-256, and unpacks them into assets/packages/root, which worker/build.sh
# copies into the image.
#
# The sandbox has no sockets, so a guest cannot install anything: what an
# agent is to have must be here. To add a package, add it and the libraries
# it needs (the D: line of its entry in Alpine's APKINDEX) to the list below,
# with the SHA-256 of the file, and mind the size: the image is held in
# memory whole, and every byte of it is taken from what a sandbox may hold of
# its own (specification §4, §5.9).
#
# Left out on purpose: the libraries git needs only to reach a server
# (libcurl, OpenSSL and what they need, 9 MiB), and the programs that use them.
#
# Python is cut down to what runs here (below): about 15 MiB of 40.
#
# All of these are guest programs of the sandbox and are not linked into it:
# bash and readline are GPL-3.0, git GPL-2.0, musl, jq, oniguruma, ncurses,
# pcre2 and zlib under permissive licences; Python under the PSF licence, and
# its libraries (bzip2, expat, libffi, mpdecimal, xz, SQLite) under permissive
# licences or in the public domain.
set -eu
cd "$(dirname "$0")/.."
mirror=https://dl-cdn.alpinelinux.org/alpine/v3.22/main/riscv64
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# Built beside what is there, which is replaced only when every package is
# fetched, checked and unpacked: a fetch that fails leaves no half of an
# image for worker/build.sh.
out=$tmp/packages
mkdir -p "$out/root"
while read -r sum package; do
  [ -n "$sum" ] || continue
  curl -fsSL -o "$tmp/$package.apk" "$mirror/$package.apk"
  echo "$sum  $tmp/$package.apk" | sha256sum -c - >/dev/null
  # Each archive is unpacked in a directory of its own, then copied over.
  mkdir "$tmp/$package"
  tar -xzf "$tmp/$package.apk" -C "$tmp/$package" 2>/dev/null
  find "$tmp/$package" -maxdepth 1 -name '.*' -type f -delete
  cp -a "$tmp/$package/." "$out/root/"
  echo "$package" >>"$out/list"
done <<'EOF'
27760752b676b78f1edca22b7d933515ea9ed3596bb7378da8d2bb81c873a3e6 musl-1.2.5-r13
0e4c048abd0e7d08aa2526ce755e82feca80e613af2065d8931a7d6b2ccdd719 bash-5.2.37-r0
4b6c7e5fd085d21aa6c2f527aec4a782111dc462615213953d9c44753e7e05fa readline-8.2.13-r1
7d88384bd34c276bafcaae52289e62b895bc5265f74369dc0ad523ef204d9607 libncursesw-6.5_p20250503-r0
8e523158d782d13d311fffde76d891812be9e4e0d5b4e30dd14ad1c21848243a ncurses-terminfo-base-6.5_p20250503-r0
08dca5f337e9a6ab30bb7190f48a4a54717b85481ae1097de9f7c7ed2681bb2f jq-1.8.2-r0
10701a6bb49a6862cb0dcfd80a45406ebcfdad414bb2233a43b891189ed6c435 oniguruma-6.9.10-r0
435aab6e568dd0fc9d128214b91aae1582dfc6796ae70a2f6f90747cd18e48ef git-2.49.1-r0
f7663832d8a2661b17bbd6552d11ebd523c6049d121f8fe9826946aed9c72225 pcre2-10.46-r1
56f35f130e09d26f40b8224947b5e0cef1d2ace090311e23bbcd0e5833bc2e17 zlib-1.4-r0
38e902b011e1218292cbc25d3259c98007e437d61159dcffb4504cfdb1b2d487 python3-3.12.16-r0
23285593a8c75c530e261e84110cf4d6ac38777d9930b33696bb27e6efae6b18 python3-pycache-pyc0-3.12.16-r0
76767f573585693791cfd8117628579a8d01dc443ed5f5068196faca26992c5c libbz2-1.0.8-r6
dfc56d77404b990d94be50e21e3a3267d9fa1ded43be3f26fd5aec2820cd6870 libexpat-2.11.0-r0
9af678e09b1f802f7ac138407bfaa9f61a15cb71aaa22f30b299d72f615b237e libffi-3.8.3-r0
4a0637470927484154bf75fa1b2c6580068a19979bcbf9164539ba29e585cc01 mpdecimal-4.0.1-r0
c11f5c6011820ac7c784be359bc573361014016db3a09bca5c85710aea07f8ba xz-libs-5.8.5-r0
593a48a455b09b3d75e3c0f8158258ddc59abb1fd4a0be642f9f8d33870bab2d sqlite-libs-3.49.2-r2
EOF

# What needs a network, which the sandbox does not have.
core="$out/root/usr/libexec/git-core"
rm -f "$core"/git-remote-http "$core"/git-remote-https "$core"/git-remote-ftp \
  "$core"/git-remote-ftps "$core"/git-http-fetch "$core"/git-http-push \
  "$core"/git-imap-send "$core"/git-daemon "$out/root/usr/bin/git-shell"

# git refuses to commit without a name. An agent sets its own with
# `git config --global`, which is kept in /root/.gitconfig.
mkdir -p "$out/root/etc"
cat >"$out/root/etc/gitconfig" <<'EOF'
[init]
	defaultBranch = main
[user]
	name = agent
	email = agent@sandbox.invalid
EOF

# Python, cut down. Alpine's is 40 MiB with its libraries; a sandbox holds
# its image in memory, so only what can run here is kept:
#
# - no tests, IDLE, tkinter, turtle, or the installer of pip (nothing can be
#   downloaded);
# - no TLS (`ssl`, and the OpenSSL libraries, 5 MiB): there are no sockets.
#   `hashlib` has its own MD5, SHA-1, SHA-2, SHA-3 and BLAKE2;
# - no `asyncio`, `multiprocessing` or `concurrent`: they need threads or
#   sockets (specification, decision S8);
# - no codecs for Chinese, Japanese and Korean encodings other than UTF-8;
# - the modules as compiled files only (`json/decoder.pyc`), without their
#   source: half the size, and no time spent compiling. A traceback into the
#   standard library then shows no source lines.
py="$out/root/usr/lib/python3.12"
rm -rf "$py/test" "$py/idlelib" "$py/tkinter" "$py/turtledemo" "$py/ensurepip" \
  "$py/pydoc_data" "$py/lib2to3" "$py/asyncio" "$py/multiprocessing" \
  "$py/concurrent" "$py"/config-3.12* "$py"/*/tests "$py"/*/test "$py"/*/idle_test \
  "$py/turtle.py" "$py/ssl.py" \
  "$out/root/usr/include" "$out/root/usr/share/man" "$out/root/usr/share/doc" \
  "$out/root/usr/bin/2to3" "$out/root/usr/bin/2to3-3.12" \
  "$out/root/usr/bin/pydoc3" "$out/root/usr/bin/pydoc3.12" \
  "$out/root"/usr/lib/libmpdec++*
dyn="$py/lib-dynload"
rm -f "$dyn"/_ssl.* "$dyn"/_hashlib.* "$dyn"/_tkinter.* "$dyn"/_gdbm.* "$dyn"/_dbm.* \
  "$dyn"/_test* "$dyn"/xx* "$dyn"/_xx* "$dyn"/_codecs_jp.* "$dyn"/_codecs_hk.* \
  "$dyn"/_codecs_cn.* "$dyn"/_codecs_kr.* "$dyn"/_codecs_tw.* "$dyn"/_codecs_iso2022.* \
  "$dyn"/_asyncio.* "$dyn"/_multiprocessing.* "$dyn"/_posixshmem.* "$dyn"/_curses*
# `x.py` with `__pycache__/x.cpython-312.pyc` becomes `x.pyc`, which Python
# imports where it would look for `x.py`.
find "$py" -type d -name __pycache__ | while read -r cache; do
  dir=$(dirname "$cache")
  for pyc in "$cache"/*.cpython-312.pyc; do
    [ -e "$pyc" ] || continue
    name=$(basename "$pyc" .cpython-312.pyc)
    # Only modules whose source is still here: the rest were removed above.
    [ -e "$dir/$name.py" ] || continue
    mv "$pyc" "$dir/$name.pyc"
    rm "$dir/$name.py"
  done
  rm -rf "$cache"
done
left=$(find "$py" -name '*.py' -not -path '*/site-packages/*')
[ -z "$left" ] || {
  echo "Python modules without a compiled file are left:" >&2
  echo "$left" >&2
  exit 1
}

rm -rf assets/packages
mkdir -p assets
mv "$out" assets/packages
echo "assets/packages/root: $(tr '\n' ' ' <assets/packages/list)"
du -sh assets/packages/root | cut -f1
