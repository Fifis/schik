# Release procedure common to the three applications of the triad: test, build with Trunk, upload dist/ over SFTP.
# Synchronised from reconciler/shared/ by sync-shared.sh: edit it there, not in an application's tools/shared/.
#
# It is sourced by the application's deploy.sh, which first changes into the application root and sets
#   APP_LABEL        name printed in messages, e.g. "Ёпрст"
#   DEFAULT_OVH_DIR  remote folder relative to the FTP home, e.g. kostyrkalu/tools/yoprst
#   PUBLIC_URL       address of the published page, ending in a slash
#
# Usage:   ./deploy.sh              test, build, ask for confirmation, upload
#          ./deploy.sh --yes        the same without the confirmation question
#          ./deploy.sh --build-only test and build dist/ without uploading
#
# Credentials are never written here: store them in ~/.netrc (chmod 600) as
#   machine ftp.cluster027.hosting.ovh.net login LOGIN password PASSWORD
# lftp reads that file when it connects to the bare hostname. The SSH host key must already be known (connect once
# with `sftp LOGIN@HOST` to accept it), otherwise lftp waits for ever.
#
# Environment overrides: OVH_HOST (SFTP host), OVH_DIR (remote folder).
# Requirements: cargo, trunk (it downloads the wasm-bindgen CLI and wasm-opt pinned in Trunk.toml into
# ~/.cache/trunk on first use), lftp.

OVH_HOST="${OVH_HOST:-ftp.cluster027.hosting.ovh.net}"
OVH_DIR="${OVH_DIR:-$DEFAULT_OVH_DIR}"
mode="${1:-}"
case "$mode" in
  "" | --yes | --build-only) ;;
  *) echo "Usage: ./deploy.sh [--yes | --build-only]" >&2; exit 2 ;;
esac

# --- 1. Native tests of the engine ------------------------------------------------------------------------------
echo "==> cargo test ($APP_LABEL)"
cargo test --locked --quiet

# --- 2. Release build: Trunk compiles the crate, runs wasm-bindgen and wasm-opt, hashes, and copies the assets -----
echo "==> trunk build --release"
trunk build --release
echo "    dist/: $(du -sh dist | cut -f1) in $(find dist -type f | wc -l) files"

if [[ "$mode" == "--build-only" ]]; then
  echo "Build complete; nothing uploaded. Preview locally with: python3 -m http.server -d dist 8080"
  exit 0
fi

# --- 3. Upload over SFTP ----------------------------------------------------------------------------------------
# Every build gives the module, its loader, and the stylesheet new hashed names, so files of earlier builds are
# deleted from the remote folder (mirror --delete). That folder must therefore belong to this application alone.
echo
echo "About to mirror dist/ to sftp://$OVH_HOST/$OVH_DIR (login from ~/.netrc)."
echo "Remote files absent from dist/ will be deleted."
if [[ "$mode" != "--yes" ]]; then
  read -rp "Proceed? [y/N] " answer
  if [[ "$answer" != "y" && "$answer" != "Y" ]]; then
    echo "Upload cancelled."
    exit 0
  fi
fi

# A bare hostname with `open` (not sftp://USER@HOST) makes lftp take the login and password from ~/.netrc.
# Files are written under temporary names and renamed, so visitors never load a half-uploaded module.
# Trunk's lock file in dist/ is a local build artefact and is never uploaded.
lftp --norc -c "
  set cmd:fail-exit yes
  set xfer:use-temp-file yes
  set net:max-retries 2
  set cmd:default-protocol sftp
  open -p 22 $OVH_HOST
  mkdir -p -f $OVH_DIR
  mirror --reverse --delete --verbose --no-perms --exclude-glob .trunk-lock dist/ $OVH_DIR/
"

wasm_file="$(cd dist && ls -- *_bg.wasm)"
echo "Done: $PUBLIC_URL"
echo "Check that the module is served as application/wasm:"
echo "  curl -sI ${PUBLIC_URL}${wasm_file} | grep -i content-type"
