#!/usr/bin/env bash
# Installs the package as `npm pack` makes it (the tarball a release
# attaches) into an empty project, then requires it from CommonJS and imports
# it from an ES module, as consumers load it.
set -euo pipefail
cd "$(dirname "$0")"
tarball="$PWD/$(npm pack --silent)"
consumer="$(mktemp -d)"
trap 'rm -rf "$consumer" "$tarball"' EXIT
cd "$consumer"
npm init -y > /dev/null
npm install --silent "$tarball"
node -e 'const c = require("@anomaorg/pa-solana-client"); if (c.TXDATA_CHUNK_SIZE !== 3856) throw new Error(`require gave TXDATA_CHUNK_SIZE ${c.TXDATA_CHUNK_SIZE}`); console.log("require: ok");'
node --input-type=module -e 'import { TXDATA_CHUNK_SIZE } from "@anomaorg/pa-solana-client"; if (TXDATA_CHUNK_SIZE !== 3856) throw new Error(`import gave TXDATA_CHUNK_SIZE ${TXDATA_CHUNK_SIZE}`); console.log("import: ok");'
