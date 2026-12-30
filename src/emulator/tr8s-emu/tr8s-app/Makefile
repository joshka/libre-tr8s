# The app for the Dock and Finder. `make` builds target/TR-8S Emulator.app, and `make install` puts it in
# ~/Applications. It opens the guides from this folder, so build it where the source stays.
NAME = TR-8S Emulator
BUILT = target/$(NAME).app
APPS = $(HOME)/Applications
ICONS = target/AppIcon.iconset

app:
	cargo build --release
	rm -rf "$(BUILT)" $(ICONS)
	mkdir -p "$(BUILT)/Contents/MacOS" "$(BUILT)/Contents/Resources"
	cp mac/Info.plist "$(BUILT)/Contents/"
	cp target/release/tr8s-app "$(BUILT)/Contents/MacOS/"
	swift mac/icon.swift $(ICONS)
	iconutil --convert icns --output "$(BUILT)/Contents/Resources/AppIcon.icns" $(ICONS)
	codesign --force --sign - "$(BUILT)"

install: app
	mkdir -p "$(APPS)"
	rm -rf "$(APPS)/$(NAME).app"
	cp -R "$(BUILT)" "$(APPS)/"

.PHONY: app install
