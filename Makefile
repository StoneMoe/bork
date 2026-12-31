# 桌面构建不需要移动 SDK。各平台在原生环境中构建。
.PHONY: dev build test test-network check package-mac mobile-bindings android-libs android android-release ios
ifdef VERSION
export BORK_VERSION := $(VERSION)
endif
POWERSHELL ?= pwsh
TARGET_DIR := $(if $(CARGO_TARGET_DIR),$(CARGO_TARGET_DIR),target)

ifeq ($(OS),Windows_NT)
FFI_LIBRARY := bork_ffi.dll
NDK := $(POWERSHELL) -NoProfile -File scripts/android-ndk.ps1
else
FFI_LIBRARY := $(if $(filter Darwin,$(shell uname -s)),libbork_ffi.dylib,libbork_ffi.so)
NDK := cargo ndk
endif

dev:
	cargo run --locked -p bork-desktop -- $(ARGS)

build:
	cargo build --locked --release -p bork-desktop
ifeq ($(OS),Windows_NT)
	$(POWERSHELL) -NoProfile -File scripts/package-windows.ps1
else
	mkdir -p build/bin
	cp "$(TARGET_DIR)/release/bork" build/bin/bork
endif

test:
	cargo test --locked --workspace

test-network:
	cargo test --locked --release -p bork-engine --lib weak_network -- --ignored --show-output
	cargo test --locked --release -p bork-core --test room group_load -- --ignored --show-output

check:
	cargo fmt --all --check
	cargo clippy --locked --workspace --all-targets -- -D warnings

package-mac: build
	sh scripts/package-macos.sh

mobile-bindings:
	cargo build --locked -p bork-ffi --features bindgen
	cargo run --locked -p bork-ffi --features bindgen --bin bork-bindgen -- generate --metadata-no-deps --no-format --language kotlin --language swift --out-dir build/bindings "$(TARGET_DIR)/debug/$(FFI_LIBRARY)"

export ANDROID_ABIS ?= arm64-v8a x86_64
android android-release ios: export BORK_VERSION ?= $(shell git describe --tags --always)
android android-release ios: export BUNDLE_VERSION ?= $(shell git rev-list --count HEAD)

android-libs: mobile-bindings
	$(NDK) $(foreach abi,$(ANDROID_ABIS),-t $(abi)) --platform 26 -o build/jniLibs build --release --locked -p bork-ffi --lib

# 直装版与调试版共用原生库构建步骤。签名密钥只交给独立的发布任务。
android-release: export BORK_ANDROID_DIRECT := 1
android-release: android-libs
	gradle -p mobile assembleRelease

android: android-libs
	gradle -p mobile assembleDebug
ifeq ($(OS),Windows_NT)
	$(POWERSHELL) -NoProfile -Command "New-Item -ItemType Directory -Path build/bin -Force | Out-Null; Copy-Item -LiteralPath mobile/build/outputs/apk/debug/Bork-debug.apk -Destination build/bin/ -ErrorAction Stop"
else
	mkdir -p build/bin
	cp mobile/build/outputs/apk/debug/Bork-debug.apk build/bin/
endif

ios: mobile-bindings
	sh scripts/build-ios.sh
