#!/usr/bin/env bash
# sangok CI: compile the packages sangok-rust changed, plus the driving core,
# for aarch64 with the same offline SDK and flags rust/tools/device_build.sh
# uses on the C3X. Display binaries are left out: they link Qualcomm EGL
# libraries that only exist on the device.
set -euo pipefail
root=$(pwd)
store=${OPENPILOT_BUILD_STORE:?}
mkdir -p "$store"
sdk=$store/sdk
mkdir -p "$sdk"
cat device-inputs/sdk.tar.zst.* | zstd -dc -T0 | tar -x -C "$sdk"
export PATH="$sdk/rust/bin:$sdk/capnp/usr/bin:$PATH"
export CARGO_HOME=$store/cargo-home CARGO_TARGET_DIR=$store/target CARGO_INCREMENTAL=0
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_DEBUG=0
export CC=/usr/bin/gcc CXX=/usr/bin/g++ AR=/usr/bin/ar RANLIB=/usr/bin/ranlib
export HOST_CC=$CC HOST_CXX=$CXX HOST_AR=$AR HOST_RANLIB=$RANLIB
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=/usr/bin/aarch64-linux-gnu-gcc-13
export LIBCLANG_PATH=/usr/lib/llvm-18/lib OPENPILOT_CAPNP=$sdk/capnp/usr/bin/capnp
export FFMPEG_DIR=$sdk/ffmpeg STARTUP_UI_RAYLIB_ROOT=$sdk/raylib OPENPILOT_ORT_ROOT=$sdk/ort
export ENCODER_LIBYUV_LIB=$sdk/libyuv/lib LOCATIOND_EIGEN_INCLUDE=$sdk/eigen PARAMSD_EIGEN_INCLUDE=$sdk/eigen
export OPENPILOT_OPENCV_ROOT=$sdk/opencv OPENPILOT_WEBCAM_OPENCV_ROOT=$sdk/opencv
rustc --version
packages=(
  sangok-h2 sangok-upload
  openpilot-card openpilot-plannerd openpilot-controlsd openpilot-jetlink
  openpilot-manager-catalog openpilot-selfdrived openpilot-radard openpilot-pandad
  openpilot-carrot-man openpilot-driving-modeld
)
args=()
for p in "${packages[@]}"; do args+=(-p "$p"); done
cargo --config 'source.crates-io.replace-with="device-vendor"' \
  --config "source.device-vendor.directory=\"$sdk/vendor\"" \
  build --manifest-path rust/Cargo.toml --locked --offline --release \
  --target aarch64-unknown-linux-gnu -j 4 "${args[@]}" 2>&1 | tee "$store/build.log"
out=$store/target/aarch64-unknown-linux-gnu/release
find "$out" -maxdepth 1 -type f -perm -u+x -printf "%f %s\n" | sort | sed "s/^/[bin] /" | tee -a "$store/build.log"
file "$out"/sangok-h2-station-alert | tee -a "$store/build.log"
mkdir -p "$root/sangok-bin"
cp "$out"/sangok-h2-station-alert "$out"/sangok-auto-upload "$root/sangok-bin/"
