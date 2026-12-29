#!/bin/sh
# build-nvk.sh OUT: Mesa's Vulkan driver for NVIDIA's cards (NVK) into OUT/libvulkan_nouveau.so, for build-graphics.sh. From the source that
# Ubuntu publishes, unchanged. OUT keeps that source, the licenses and the build.
# Needs gcc, g++, flex, bison, cargo, python3 with venv, mako, yaml and packaging, glslang-tools, spirv-tools, libclang-dev, and the headers of LLVM 19,
# libclc 19, the SPIR-V translator 19 and libdrm. LLVM works only while building: the driver has some programs for the card in OpenCL C.
set -eu
# Ubuntu's archive as it was on a day: it stays there when the packages have newer versions.
snapshot=https://snapshot.ubuntu.com/ubuntu/20261229T000000Z
version=26.2.4
sum=bce5f7fbebb934373b86c999a064d52fb5065878dc57f287f95346648ec832e9
meson=1.13.1
meson_sum=a00d772ab99f1388b360f9641563927261b27856f61d0f34e3efee791967acf7
mkdir -p "$1"
out=$(realpath "$1")
curl --fail --silent --show-error --location --output "$out/mesa.tar.xz" "$snapshot/pool/main/m/mesa/mesa_$version.orig.tar.xz"
echo "$sum  $out/mesa.tar.xz" | sha256sum --check
src=$out/source build=$out/build tools=$out/tools
rm -rf "$src" "$build"
mkdir -p "$src"
tar -xJf "$out/mesa.tar.xz" -C "$src" --strip-components=1

# Mesa wants newer ones than Ubuntu 24.04 has.
/usr/bin/python3 -m venv --system-site-packages "$tools/python"
echo "meson==$meson --hash=sha256:$meson_sum" >"$tools/python/requirements.txt"
"$tools/python/bin/pip" install --quiet --disable-pip-version-check --only-binary=:all: --require-hashes --no-deps -r "$tools/python/requirements.txt"
cargo install --quiet --locked --root "$tools" bindgen-cli@0.73.2 cbindgen@0.29.4
PATH=$tools/python/bin:$tools/bin:/usr/lib/llvm-19/bin:$PATH
export PATH SOURCE_DATE_EPOCH=1767225600 LC_ALL=C

# Mesa's build fetches the crates that NVK's compiler uses, with the checksums in its own source.
map="-ffile-prefix-map=$src=. -ffile-prefix-map=$build=."
rust="--remap-path-prefix=$src=.,--remap-path-prefix=$build=."
if ! { meson setup "$build" "$src" --buildtype=release -Dc_args="$map" -Dcpp_args="$map" -Drust_args="$rust" \
    -Dvulkan-drivers=nouveau -Dgallium-drivers= -Dplatforms= -Dglx=disabled -Degl=disabled -Dgbm=disabled -Dopengl=false \
    -Dgles1=disabled -Dgles2=disabled -Dllvm=enabled -Dshared-llvm=enabled -Dvideo-codecs= -Dvulkan-layers= -Dtools= &&
    ninja -C "$build" -j"${JOBS:-$(nproc)}" src/nouveau/vulkan/libvulkan_nouveau.so; } >"$out/build.log" 2>&1; then
    tail -40 "$out/build.log"
    exit 1
fi
strip --strip-unneeded -o "$out/libvulkan_nouveau.so" "$build/src/nouveau/vulkan/libvulkan_nouveau.so"
# LLVM must not have come along: it is larger than all the rest of the guest.
if ldd "$out/libvulkan_nouveau.so" | grep -E 'LLVM|not found'; then exit 1; fi
ls -l "$out/libvulkan_nouveau.so"
