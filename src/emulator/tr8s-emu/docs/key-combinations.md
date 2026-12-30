# Buttons to press together, and how to do it in the app

Every combination in the TR-8S reference manual for v3.00 (`TR-8S_Reference_eng05_W.pdf`, whose pages the table
gives) and in the owner's manual (`TR-8S_eng03_W.pdf`, which has no others).

- **Keyboard and mouse together:** hold the key and click, or turn the knob with the wheel or by dragging.
- **Mouse alone:** a right-click holds a button down until it's clicked again, Esc is pressed, or the yellow
  “Holding …” in the toolbar is clicked. The toolbar's lock does the same for the next button you click.
- **Keyboard alone:** ⌘L keeps the next button down, for three keys at once or for ⌘ shortcuts.

**Confirmed** on v3.00 in the emulator: the firmware takes each of these for a combination, and not for one button
after another (`the_firmware_takes_each_combination_for_one` and the tests beside it in
`tr8s-app/src/keys/tests.rs`). The same file tries each one through the app with keys alone and with the mouse
alone. What a real keyboard can't show there: some send only two or three letter keys at once. ⌘L gets around that.

Not possible in the emulator: SHIFT at power-on, for update mode. That belongs to the boot loader, which isn't
emulated. The app can restart with SHIFT held, but nothing looks at it.

<!-- Made from COMBOS in tr8s-app/src/keys.rs -->

| Together | Does | When | Page | Keyboard | Mouse |
| --- | --- | --- | --- | --- | --- |
| SHIFT + PTN SELECT | pattern settings |  | 17, 54 | hold ⇧, press Z | right-click SHIFT, click PTN SELECT |
| SHIFT + KIT | kit edit |  | 24, 54 | hold ⇧, press 9 | right-click SHIFT, click KIT |
| SHIFT + INST | inst edit |  | 32, 54 | hold ⇧, press 0 | right-click SHIFT, click INST |
| SHIFT + SAMPLE | sample edit |  | 42, 54 | hold ⇧, press - | right-click SHIFT, click SAMPLE |
| SHIFT + CTRL SELECT | mixer |  | 15, 54 | hold ⇧, press O | right-click SHIFT, click CTRL SELECT |
| SHIFT + AUTO FILL IN ON | fill in edit |  | 11, 19, 54 | hold ⇧, press \ | right-click SHIFT, click AUTO FILL IN ON |
| SHIFT + MOTION ON | erase motion |  | 16, 54 | hold ⇧, press B | right-click SHIFT, click MOTION ON |
| SHIFT + INST PLAY | step loop |  | 23, 54 | hold ⇧, press M | right-click SHIFT, click INST PLAY |
| SHIFT + SUB | sub step or flam |  | 19, 21, 22, 54 | hold ⇧, press V | right-click SHIFT, click SUB |
| SHIFT + WRITE | save pattern and kit |  | 8, 18, 31, 55 | hold ⇧, press = | right-click SHIFT, click WRITE |
| SHIFT + START/STOP | restart or silence | while playing, or stopped | 4, 11, 15, 54 | hold ⇧, press space | right-click SHIFT, click START/STOP |
| SHIFT + ENTER | tap tempo | tap three times or more; some lists: go on, or name the file | 14, 38, 43, 55 | hold ⇧, press ↩ | right-click SHIFT, click ENTER |
| SHIFT + COPY | nudge − | in names: erase a letter | 15, 17, 54 | hold ⇧, press P | right-click SHIFT, click COPY |
| SHIFT + UTILITY | nudge + | in names: insert a letter | 15, 17, 54 | hold ⇧, press [ | right-click SHIFT, click UTILITY |
| SHIFT + pads 1–16 | weak beat | TR-REC, an instrument selected; pads 1–11 play one in INST PLAY | 19, 21, 22, 54 | hold ⇧, press 1–8 Q–I | right-click SHIFT, click pads 1–16 |
| SHIFT + BD–RC | solo | while MUTE is lit | 13 | hold ⇧, press A–' | right-click SHIFT, click BD–RC |
| SHIFT + A–H | start of that variation | while playing | 15, 54 | hold ⇧, press ⌥1–8 | right-click SHIFT, click A–H |
| SHIFT + VALUE | big steps | also inst categories, and letter case in names | 4, 17, 32, 54 | hold ⇧, press ↑↓ | right-click SHIFT, turn VALUE |
| SHIFT + TEMPO | 0.1 BPM |  | 14, 55 | hold ⇧, press ←→ | right-click SHIFT, turn TEMPO |
| SHIFT + MASTER FX CTRL | master FX edit |  | 54 | ⌥ arrows to the knob, then ↑↓, holding ⇧ | right-click SHIFT, turn MASTER FX CTRL |
| SHIFT + any knob or fader | show its value |  | 15, 54 | ⌥ arrows to the knob, then ↑↓, holding ⇧ | right-click SHIFT, turn any knob or fader |
| SHIFT + Device > Connect USB | storage mode | pattern stopped, USB not connected yet | 52, 55 | ⌘L, ⇧, then ⌘U | right-click SHIFT, choose Device > Connect USB |
| PTN SELECT + pads 1–8 | bank |  | 6, 11 | hold Z, press 1–8 | right-click PTN SELECT, click pads 1–8 |
| PTN SELECT + SAMPLE | random pattern |  | 12, 54 | hold Z, press - | right-click PTN SELECT, click SAMPLE |
| pads 1–16 + pads 1–16 | chain the patterns between | PTN SELECT | 11 | hold 1–8 Q–I, press 1–8 Q–I | right-click pads 1–16, click pads 1–16 |
| A–H + A–H | play both |  | 11 | hold ⌥1–8, press ⌥1–8 | right-click A–H, click A–H |
| BD–RC + BD–RC | select both | LAST | 11 | hold A–', press A–' | right-click BD–RC, click BD–RC |
| TR-REC + A–H | record there | TR-REC | 11, 15, 54 | hold X, press ⌥1–8 | right-click TR-REC, click A–H |
| TR-REC + ACCENT LEVEL | master probability |  | 17 | ⌥ arrows to the knob, then ↑↓, holding X | right-click TR-REC, turn ACCENT LEVEL |
| TR-REC + trigger pad | record the inst pad or not | TR-REC, an instrument selected | 21, 55 | hold X, press ⌥↩ | right-click TR-REC, click trigger pad |
| SUB + VALUE | divisions |  | 19, 21, 22, 54 | hold V, press ↑↓ | right-click SUB, turn VALUE |
| SUB + pads 1–16 | sub step | TR-REC, an instrument selected; a tap on SUB keeps it on | 19, 21, 22, 54 | hold V, press 1–8 Q–I | right-click SUB, click pads 1–16 |
| MOTION ON + CLEAR | clear motion |  | 16, 54 | hold B, press ⌫ | right-click MOTION ON, click CLEAR |
| MOTION ON + BD–RC | clear the track's motion |  | 16, 54 | hold B, press A–' | right-click MOTION ON, click BD–RC |
| MOTION ON + A–H | clear the variation's motion |  | 16, 54 | hold B, press ⌥1–8 | right-click MOTION ON, click A–H |
| MOTION ON + any knob or fader | clear the knob's motion |  | 16, 54 | ⌥ arrows to the knob, then ↑↓, holding B | right-click MOTION ON, turn any knob or fader |
| MOTION REC + any knob or fader | record motion while held | while playing | 16 | ⌥ arrows to the knob, then ↑↓, holding N | right-click MOTION REC, turn any knob or fader |
| INST PLAY + pads 12–13 | keep the roll on |  | 22 | hold M, press R–T | right-click INST PLAY, click pads 12–13 |
| INST PLAY + pads 12–13 + pads 1–11 | roll that goes on |  | 22, 55 | hold M and R–T, press 1–8 Q–E | right-click INST PLAY and pads 12–13, click pads 1–11 |
| pads 12–13 + pads 1–11 | play a roll | INST PLAY | 6, 22, 55 | hold R–T, press 1–8 Q–E | right-click pads 12–13, click pads 1–11 |
| AUTO FILL IN ON + pads 14–16 | fill in |  | 13, 54 | hold \, press Y–I | right-click AUTO FILL IN ON, click pads 14–16 |
| AUTO FILL IN ON + A–H | variation as fill in |  | 13, 54 | hold \, press ⌥1–8 | right-click AUTO FILL IN ON, click A–H |
| MANUAL TRIG + VALUE | scatter depth | fill in type SCATTER | 11, 13, 54 | hold /, press ↑↓ | right-click MANUAL TRIG, turn VALUE |
| MUTE + BD–RC | mute |  | 13, 55 | hold ., press A–' | right-click MUTE, click BD–RC |
| MUTE + CLEAR | unmute all |  | 13 | hold ., press ⌫ | right-click MUTE, click CLEAR |
| MUTE + UTILITY | mark tempo |  | 14, 55 | hold ., press [ | right-click MUTE, click UTILITY |
| MUTE + COPY | marked tempo |  | 14, 55 | hold ., press P | right-click MUTE, click COPY |
| WRITE + PTN SELECT | save pattern |  | 18, 31, 55 | hold =, press Z | right-click WRITE, click PTN SELECT |
| WRITE + KIT | save kit |  | 18, 31, 55 | hold =, press 9 | right-click WRITE, click KIT |
| COPY + PTN SELECT | copy pattern |  | 18, 55 | hold P, press Z | right-click COPY, click PTN SELECT |
| COPY + KIT | copy kit |  | 18, 24, 55 | hold P, press 9 | right-click COPY, click KIT |
| COPY + INST | copy inst |  | 18, 55 | hold P, press 0 | right-click COPY, click INST |
| COPY + BD–RC | copy track |  | 18, 55 | hold P, press A–' | right-click COPY, click BD–RC |
| COPY + A–H | copy variation |  | 18, 55 | hold P, press ⌥1–8 | right-click COPY, click A–H |
| CLEAR + pads 1–16 | delete pattern | PTN SELECT | 12, 18, 55 | hold ⌫, press 1–8 Q–I | right-click CLEAR, click pads 1–16 |
| CLEAR + A–H | clear variation |  | 12, 18, 55 | hold ⌫, press ⌥1–8 | right-click CLEAR, click A–H |
| CLEAR + Device > Restart | factory reset |  | 48 | ⌘L, ⌫, then ⌘R | right-click CLEAR, choose Device > Restart |
| UTILITY + PTN SELECT | reload pattern |  | 55 | hold [, press Z | right-click UTILITY, click PTN SELECT |
| UTILITY + KIT | reload controllers |  | 55 | hold [, press 9 | right-click UTILITY, click KIT |
| UTILITY + INST | reload the inst's controllers | INST screen, so press INST first (the manual doesn't say) | 55 | hold [, press 0 | right-click UTILITY, click INST |
| UTILITY + A–H | reload variation |  | 55 | hold [, press ⌥1–8 | right-click UTILITY, click A–H |
| UTILITY + BD–RC | reload track |  | 55 | hold [, press A–' | right-click UTILITY, click BD–RC |
| UTILITY + any knob or fader | reload that knob |  | 15, 18 | ⌥ arrows to the knob, then ↑↓, holding [ | right-click UTILITY, turn any knob or fader |
| UTILITY + SAMPLE + BD–RC | reload that inst |  | 12, 55 | hold [ and -, press A–' | right-click UTILITY and SAMPLE, click BD–RC |
| UTILITY + SAMPLE + INST | reload every inst |  | 12, 55 | hold [ and -, press 0 | right-click UTILITY and SAMPLE, click INST |
| SAMPLE + BD–RC | random inst |  | 12, 55 | hold -, press A–' | right-click SAMPLE, click BD–RC |
| SAMPLE + INST | random kit |  | 12, 55 | hold -, press 0 | right-click SAMPLE, click INST |
| KIT + INST | search tones |  | 32 | hold 9, press 0 | right-click KIT, click INST |
| KIT + REVERB LEVEL | reverb time |  | 54 | ⌥ arrows to the knob, then ↑↓, holding 9 | right-click KIT, turn REVERB LEVEL |
| KIT + DELAY LEVEL | delay into reverb |  | 54 | ⌥ arrows to the knob, then ↑↓, holding 9 | right-click KIT, turn DELAY LEVEL |
| ENTER + VALUE | change the value, or steps of 10 |  | 17, 32, 54, 55 | hold ↩, press ↑↓ | right-click ENTER, turn VALUE |
| CTRL SELECT + BD–RC | what its CTRL does |  | 14, 54 | hold O, press A–' | right-click CTRL SELECT, click BD–RC |
| CTRL SELECT + any knob or fader | choose what CTRL does | CTRL knobs | 14, 54 | ⌥ arrows to the knob, then ↑↓, holding O | right-click CTRL SELECT, turn any knob or fader |
| CTRL SELECT + MASTER FX CTRL | choose what MASTER FX does |  | 14, 54 | ⌥ arrows to the knob, then ↑↓, holding O | right-click CTRL SELECT, turn MASTER FX CTRL |
| BD–RC + pads 1–16 | alternate sound, or keep a step loop on |  | 19, 22, 23, 54, 55 | hold A–', press 1–8 Q–I | right-click BD–RC, click pads 1–16 |
| BD–RC + CLEAR | clear track |  | 12, 18, 19, 21, 55 | hold A–', press ⌫ | right-click BD–RC, click CLEAR |
| BD–RC + REVERB LEVEL | reverb send |  | 13, 54 | ⌥ arrows to the knob, then ↑↓, holding A–' | right-click BD–RC, turn REVERB LEVEL |
| BD–RC + DELAY LEVEL | delay send |  | 13, 54 | ⌥ arrows to the knob, then ↑↓, holding A–' | right-click BD–RC, turn DELAY LEVEL |
| BD–RC + MASTER FX CTRL | inst FX |  | 37, 54 | ⌥ arrows to the knob, then ↑↓, holding A–' | right-click BD–RC, turn MASTER FX CTRL |
| CC + RC | trigger out steps |  | 5, 19, 54 | hold ;, press ' | right-click CC, click RC |
| BD–RC + BD–RC | group them | KIT edit, once a long press shows INST GROUP | 24, 55 | hold A–', press A–' | right-click BD–RC, click BD–RC |
| pads 1–16 + ACCENT LEVEL | step velocity | TR-REC | 19, 54 | ⌥ arrows to the knob, then ↑↓, holding 1–8 Q–I | right-click pads 1–16, turn ACCENT LEVEL |
| pads 1–16 + any knob or fader | step motion | TR-REC | 16 | ⌥ arrows to the knob, then ↑↓, holding 1–8 Q–I | right-click pads 1–16, turn any knob or fader |
| pads 1–16 + COPY | previous step value | TR-REC, after a long press | 16, 20 | hold 1–8 Q–I, press P | right-click pads 1–16, click COPY |
| pads 1–16 + UTILITY | next step value | TR-REC, after a long press | 16, 20 | hold 1–8 Q–I, press [ | right-click pads 1–16, click UTILITY |
| pads 1–16 + CLEAR | clear step value | TR-REC, after a long press | 16, 20 | hold 1–8 Q–I, press ⌫ | right-click pads 1–16, click CLEAR |
| pads 1–16 + VALUE | step value, or roll | TR-REC after a long press, or step loop | 16, 23, 55 | hold 1–8 Q–I, press ↑↓ | right-click pads 1–16, turn VALUE |
| pads 1–16 + SUB | roll | step loop | 23 | hold 1–8 Q–I, press V | right-click pads 1–16, click SUB |
