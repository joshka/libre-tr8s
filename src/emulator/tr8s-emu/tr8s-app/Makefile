# The app for the Dock and Finder. `make` builds target/TR-8S Emulator.app, and `make install` puts it in
# ~/Applications. It opens the guides from this folder, so build it where the source stays.
NAME = TR-8S Emulator
BUILT = target/$(NAME).app
APPS = $(HOME)/Applications
ICONS = target/AppIcon.iconset
# The version is the one in Cargo.toml. The build is the number of commits to the emulator, so it only goes up.
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
BUILD := $(shell git rev-list --count HEAD -- .. 2>/dev/null || echo 0)
COMMIT := $(shell git describe --always --dirty=+changes --exclude='*' 2>/dev/null || echo unknown)

app:
	TR8S_VERSION="$(VERSION) ($(BUILD), $(COMMIT))" cargo build --release
	rm -rf "$(BUILT)" $(ICONS)
	mkdir -p "$(BUILT)/Contents/MacOS" "$(BUILT)/Contents/Resources"
	cp mac/Info.plist "$(BUILT)/Contents/"
	plutil -replace CFBundleShortVersionString -string "$(VERSION)" "$(BUILT)/Contents/Info.plist"
	plutil -replace CFBundleVersion -string "$(BUILD)" "$(BUILT)/Contents/Info.plist"
	cp mac/Credits.html "$(BUILT)/Contents/Resources/"
	python3 -I mac/notices.py > "$(BUILT)/Contents/Resources/Notices.txt"
	cp target/release/tr8s-app "$(BUILT)/Contents/MacOS/"
	swift mac/icon.swift $(ICONS)
	iconutil --convert icns --output "$(BUILT)/Contents/Resources/AppIcon.icns" $(ICONS)
	codesign --force --sign - "$(BUILT)"

install: app
	mkdir -p "$(APPS)"
	rm -rf "$(APPS)/$(NAME).app"
	cp -R "$(BUILT)" "$(APPS)/"

.PHONY: app install
