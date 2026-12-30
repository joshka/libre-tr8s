# The sound device for the emulator's USB audio. `make install` asks for an administrator's password,
# and all sound on the Mac stops for a moment.
BUNDLE = build/TR8SEmulator.driver
HAL = /Library/Audio/Plug-Ins/HAL
FLAGS = -std=c17 -O2 -Wall -Wextra -Wno-unused-parameter -Wno-four-char-constants -Werror -mmacosx-version-min=13.0 -framework CoreFoundation

$(BUNDLE): driver.c Info.plist Makefile
	mkdir -p $(BUNDLE)/Contents/MacOS
	cp Info.plist $(BUNDLE)/Contents/
	clang $(FLAGS) -arch arm64 -arch x86_64 -bundle -fvisibility=hidden driver.c -o $(BUNDLE)/Contents/MacOS/TR8SEmulator
	codesign --force --sign - $(BUNDLE)

test: $(BUNDLE)
	clang $(FLAGS) -Wno-unused-function test.c -o build/test
	build/test $(BUNDLE)

install: test
	sudo rm -rf $(HAL)/TR8SEmulator.driver
	sudo cp -R $(BUNDLE) $(HAL)/
	sudo chown -R root:wheel $(HAL)/TR8SEmulator.driver
	sudo killall coreaudiod

uninstall:
	sudo rm -rf $(HAL)/TR8SEmulator.driver
	sudo killall coreaudiod

.PHONY: test install uninstall
