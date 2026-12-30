# Sound to and from a music program

In the app, Help > Using a Music Program opens this page.

How to record the emulated TR-8S in a music program on the same Mac, and how to play from that program into the TR-8S.
The steps name Ableton Live; others have the same settings under other names. For notes and clock, see
[USB](../README.md#usb).

| You want to | In the app's Settings (⌘,), under Sound |
| --- | --- |
| [Record the drums](#record-the-drums) | Play through: USB |
| [Play into the TR-8S](#play-into-the-tr-8s) | Take sound from music programs |

You can use both at once.

## Install the sound device

The two programs meet at a sound device called “TR-8S (emulator)”. Install it once:

1. Save your work, and quit the emulator and every program that is playing or recording. All sound on the Mac stops for a
   moment.
2. In Terminal, go to the emulator's folder and run this. It asks for an administrator's password.

   ```sh
   make -C usb-device install
   ```

If you installed it before it could take sound from music programs, do the same again. Its name and ID stay the same, so
projects that record from it still find it. `make -C usb-device uninstall` takes it out.

## Record the drums

1. In the app, open Settings (⌘,) and set Sound > Play through to USB. This connects USB if needed.
2. In Live's audio settings, choose “TR-8S (emulator)” as the input device and set the sample rate to 96000. Under Input
   Config, turn on the channels you want.
3. On an audio track, choose Ext. In and then the channel, and record.

The app no longer plays through the Mac's speakers, as you would hear everything twice if the music program plays it too.
To hear it from the app all the same, turn on Also play on this Mac there. Setting Play through to This Mac goes back to
the speakers alone. The app remembers these choices for the next start, but not with `--no-save`. If the device is missing then, sound plays on
this Mac and the app says why.

The sound is quiet. That is the TR-8S's own level, so turn it up in the music program.

### A channel for each drum

At first only channels 1 and 2 have the drums. To give each drum its own:

1. Press UTILITY, turn to `USB Audio`, press ENTER, turn to `INDIV` and press ENTER.
2. Store it with WRITE, System, or it is `ASGN` again at the next start.

| Channel | At `INDIV` | At `ASGN`, as set at first |
| --- | --- | --- |
| 1, 2 | The mix, left and right | The same |
| 3 | BD, bass drum | ASSIGN OUT 1 |
| 4 | SD, snare drum | ASSIGN OUT 2 |
| 5 | LT, low tom | ASSIGN OUT 3 |
| 6 | MT, mid tom | ASSIGN OUT 4 |
| 7 | HT, high tom | ASSIGN OUT 5 |
| 8 | RS, rim shot | ASSIGN OUT 6 |
| 9 | HC, hand clap | Silent |
| 10 | CH, closed hi-hat | Silent |
| 11 | OH, open hi-hat | Silent |
| 12 | CC, crash cymbal | Silent |
| 13 | RC, ride cymbal | Silent |
| 14 | EXT IN | Silent |

At `ASGN`, channels 3 to 8 are silent too until you send drums to the ASSIGN OUT jacks.

## Play into the TR-8S

1. In the app, open Settings (⌘,) and turn on Sound > Take sound from music programs. This connects USB if needed. The first time, macOS asks
   whether the app may use the microphone. Allow it: macOS asks this for anything that can be recorded, and the app
   opens no microphone for this.
2. In Live's audio settings, choose “TR-8S (emulator)” as the output device and set the sample rate to 96000.
3. Play. You hear it from the app, mixed with the drums.

| Channel | Goes to |
| --- | --- |
| 1, 2 | MIX OUT, left and right, with the drums. Record Sound in the app has them too |
| 3–8 | ASSIGN OUT 1 to 6, which the app doesn't play |

As in a TR-8S, none of it goes back over USB, so a recording in the music program has only the drums. It arrives at least
20 ms late. The app starts with this off each time.

Turning it off there ends it, and so does disconnecting USB.

## If something is wrong

| What happens | What to do |
| --- | --- |
| “TR-8S (emulator)” isn't in the music program's list | Install the device, then start the music program again |
| The app says the device isn't installed, or is an older one that can only send | Install it as above |
| Drums play on channels 1 and 2 only | Set `USB Audio` to `INDIV`. The app says so too |
| The music program plays, but you hear nothing | In Settings, turn on Take sound from music programs. If sound also goes to USB, turn on Also play on this Mac. Check that it plays on channels 1 and 2 |
| The app says macOS doesn't let it use the microphone | Allow it in System Settings > Privacy & Security > Microphone, then turn it on again. Building the app anew can make macOS ask again |
| The drums get quiet when the music program plays | Turn the music program down. The app lowers everything together when it gets loud |
| You hear the drums twice | The music program plays them as well as the app. In Live, set the track's Monitor to Off, or turn off Also play on this Mac in the app's Settings |

The inspector (⌥⌘I) shows the level that comes in, as “From Mac programs, over USB”, while that is on.
