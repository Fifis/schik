#!/usr/bin/env bash
# Test, build, and upload ШиК to OVH. The procedure is shared by the three applications of the triad and lives in
# tools/shared/deploy-common.sh; run `./deploy.sh --build-only` to build dist/ without uploading.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

APP_LABEL="ШиК"
DEFAULT_OVH_DIR="kostyrkalu/tools/schik"
PUBLIC_URL="https://kostyrka.lu/tools/schik/"

source tools/shared/deploy-common.sh
