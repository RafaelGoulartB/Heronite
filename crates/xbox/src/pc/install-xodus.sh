#!/usr/bin/env bash
# Build the Heronite Xodus pair with binary Secret Service storage.
# --update keeps a backup of the old pair. --wine builds Wine separately.
set -euo pipefail
umask 077

client=75c6fe755b245cfdb31086697c0d188e855c969a
wine=eab69739f15180b96797645ccade44c1c4414980
tools="${HERONITE_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/heronite}/tools"
[[ $(uname -sm) == "Linux x86_64" && $EUID -ne 0 && $tools == /* ]] || {
    echo "Run as a regular user on x86-64 Linux with an absolute data directory." >&2
    exit 1
}
backup=
case "${1:-}" in
    "") repo=xodus; revision=$client; dest="$tools/xodus" ;;
    --update|--keyring) repo=xodus; revision=$client; dest="$tools/xodus"; backup="$tools/xodus-original" ;;
    --wine) repo=wine; revision=$wine; dest="$tools/wine/Xodus-Wine-${wine:0:7}" ;;
    *) echo "Usage: install-xodus.sh [--wine|--update]" >&2; exit 2 ;;
esac
can_upgrade() {
    [[ -d $dest && ! -L $dest && -f $dest/REVISION && ! -L $dest/REVISION && $(<"$dest/REVISION") == "$client" &&
       ! -e $backup && ! -L $backup && ! -e $tools/xbox/signed-in && ! -L $tools/xbox/signed-in ]]
}
if [[ -n $backup ]]; then
    can_upgrade || { echo "Expected a signed-out, original Heronite Xodus build." >&2; exit 1; }
elif [[ -e $dest || -L $dest ]]; then
    echo "Already present: $dest" >&2
    exit 1
fi

mkdir -p "${dest%/*}"
stage=$(mktemp -d "$tools/.xodus.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
# Keep the whole build in its own process group. If the app exits, only
# this shell receives the parent-death signal. Forward it to every worker.
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
set -m
(
    set +m
    export GIT_TERMINAL_PROMPT=0
    git init -q "$stage/src"
    cd "$stage/src"
    git fetch --depth 1 "https://github.com/xodus-gaming/$repo.git" "$revision"
    git checkout --quiet --detach FETCH_HEAD
    [[ $(git rev-parse HEAD) == "$revision" ]]

    if [[ $repo == xodus ]]; then
        git apply - <<'PATCH'
diff --git a/crates/xodus/src/tokens/backend/keychain.rs b/crates/xodus/src/tokens/backend/keychain.rs
index 6aa6cde..c54c040 100644
--- a/crates/xodus/src/tokens/backend/keychain.rs
+++ b/crates/xodus/src/tokens/backend/keychain.rs
@@ -4,7 +4,21 @@ pub struct KeychainBackend;

+// Reuse the registered device, but keep this session separate from stock
+// Xodus clients, which expect plain JSON in their Secret Service entries.
+fn entry(key: &str) -> keyring_core::Result<keyring_core::Entry> {
+    if key == "dev_license" {
+        crate::secrets::get_entry(key)
+    } else {
+        keyring_core::Entry::new("Xodus Service (Heronite)", key)
+    }
+}
+
 impl TokenBackend for KeychainBackend {
     fn get(&self, key: &str) -> Result<Option<Vec<u8>>, TokenStoreError> {
-        let entry = crate::secrets::get_entry(key)?;
-        match entry.get_secret() {
-            Ok(bytes) => Ok(Some(bytes)),
+        match entry(key)?.get_secret() {
+            Ok(mut bytes) => {
+                if bytes.last() == Some(&0) {
+                    bytes.pop();
+                }
+                Ok(Some(bytes))
+            }
             Err(keyring_core::Error::NoEntry) => Ok(None),
@@ -15,3 +29,10 @@ impl TokenBackend for KeychainBackend {
     fn set(&self, key: &str, value: &[u8]) -> Result<(), TokenStoreError> {
-        Ok(crate::secrets::get_entry(key)?.set_secret(value)?)
+        // A trailing NUL makes GNOME Keyring treat the JSON as binary.
+        // Otherwise its text format reinterprets backslashes on reload.
+        if key == "dev_license" {
+            return Ok(entry(key)?.set_secret(value)?);
+        }
+        let mut binary = value.to_vec();
+        binary.push(0);
+        Ok(entry(key)?.set_secret(&binary)?)
     }
@@ -19,3 +40,3 @@ impl TokenBackend for KeychainBackend {
     fn remove(&self, key: &str) -> Result<(), TokenStoreError> {
-        Ok(crate::secrets::get_entry(key)?.delete_credential()?)
+        Ok(entry(key)?.delete_credential()?)
     }
PATCH
        cargo build --locked --release --target-dir "$stage/target" -p xodus-cli -p xodus-service
        mkdir "$stage/ready"
        install -m 700 "$stage/target/release/"{xodus-cli,xodus-service} "$stage/ready/"
    else
        git submodule update --init --depth 1 -- dlls/xgameruntime
        ./autogen.sh
        mkdir "$stage/build"
        cd "$stage/build"
        # This revision uses FFmpeg's removed AVBSFInternal API. Keep GStreamer.
        ../src/configure --prefix="$dest" --enable-archs=i386,x86_64 --disable-tests --with-mingw=clang --without-ffmpeg
        make -j"${JOBS:-2}"
        make install DESTDIR="$stage/root"
        mv "$stage/root$dest" "$stage/ready"
        [[ -x $stage/ready/bin/wine && -x $stage/ready/bin/wineserver ]]
    fi
) &
build=$!
trap 'kill -TERM -- "-$build" 2>/dev/null || :; wait "$build" || :; exit 130' HUP INT TERM
wait "$build"
trap 'exit 130' HUP INT TERM
if [[ $repo == xodus ]]; then revision+=+keyring; fi
printf '%s\n' "$revision" > "$stage/ready/REVISION"
if [[ -n $backup ]]; then
    can_upgrade || exit 1
    trap '' HUP INT TERM
    mv -T -- "$dest" "$backup"
    mv -T -- "$stage/ready" "$dest" || { mv -T -- "$backup" "$dest"; exit 1; }
else
    mv -T -- "$stage/ready" "$dest"
fi
printf 'Installed %s\n' "$dest"
