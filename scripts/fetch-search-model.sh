#!/usr/bin/env bash
# Installs the on-device model for search by meaning (docs/SEARCH.md): Model2Vec "potion-base-8M" (MIT licence,
# about 30 MB, three files) from Hugging Face into the app's models folder. Run once; the app picks the model up
# within a minute and prepares existing meetings in the background. Nothing else in the app uses the network for this.
#
#   scripts/fetch-search-model.sh            # default location
#   MT_MODELS_DIR=/path scripts/fetch-search-model.sh
set -euo pipefail

MODEL="potion-base-8M"
REPO="https://huggingface.co/minishlab/${MODEL}/resolve/main"
if [[ -n "${MT_MODELS_DIR:-}" ]]; then
  MODELS="$MT_MODELS_DIR"
elif [[ "$(uname)" == "Darwin" ]]; then
  MODELS="$HOME/Library/Application Support/MeetingsTracker/models"
else
  MODELS="${XDG_DATA_HOME:-$HOME/.local/share}/MeetingsTracker/models"
fi
DEST="$MODELS/search/$MODEL"
TMP="$DEST.part"

rm -rf "$TMP"
mkdir -p "$TMP"
for f in config.json tokenizer.json model.safetensors; do
  echo "[search-model] downloading $f"
  curl --fail --location --silent --show-error --retry 3 -o "$TMP/$f" "$REPO/$f"
done
# A model file that is only an HTML error page would be tiny.
size=$(wc -c < "$TMP/model.safetensors")
if (( size < 5000000 )); then
  echo "[search-model] model.safetensors is only $size bytes; download looks wrong" >&2
  exit 1
fi
rm -rf "$DEST"
mv "$TMP" "$DEST"
echo "[search-model] installed to $DEST"
