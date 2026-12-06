#!/usr/bin/env bash
# Build the release version and mirror dist/ to the OVH web hosting over FTPS.
#
# Usage:  ./deploy.sh ftp.cluster027.hosting.ovh.net kostyrkalu/tools/schik
#
# The login and password are NOT stored here: put them into ~/.netrc (chmod 600) as
#   machine ftp.clusterXXX.hosting.ovh.net login YOUR_FTP_LOGIN password YOUR_FTP_PASSWORD
# lftp reads that file automatically. Requires: sudo apt install lftp
set -euo pipefail

host="${1:?FTP host, e.g. ftp.cluster027.hosting.ovh.net}"
remote_dir="${2:?remote folder, e.g. kostyrkalu/tools/schik}"

# Build from the folder of this script, wherever it is called from.
cd "$(dirname "$0")"
trunk build --release

# mirror -R uploads local → remote; --delete removes the old hashed .js/.wasm/.css files of previous builds,
# so use a folder that belongs to the typographer alone. Hidden files (.htaccess) are included by mirror.
# ftp:ssl-force encrypts the password and data (FTPS); OVH supports it.
lftp -e "set ftp:ssl-force true; set ssl:verify-certificate yes; \
  mkdir -p -f ${remote_dir}; mirror -R --delete --verbose dist/ ${remote_dir}/; bye" "${host}"

# The first component of the FTP path is the hosting's root folder (www/, kostyrkalu/, …) and is not part of the
# public URL: `${remote_dir#*/}` strips it, so kostyrkalu/tools/schik becomes tools/schik.
public_path="${remote_dir#*/}"
# The freshly built module has a content hash in its name; take it from dist/ to print a ready-made check.
wasm_file="$(basename dist/*_bg.wasm)"
echo "Готово. Проверьте тип .wasm (ожидается application/wasm):"
echo "  curl -sI https://ВАШ-ДОМЕН/${public_path}/${wasm_file} | grep -i content-type"

