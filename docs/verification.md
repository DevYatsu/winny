# Manual verification

Checks that need a human on a real Mac. Close each issue once its boxes pass. Build with `./scripts/bundle.sh` and follow `~/Library/Logs/winny.log`. Spike checks (#2, #3) are in [spikes.md](spikes.md).

## #5 Live microphone level

- [ ] The first Option+A shows the microphone permission prompt.
- [ ] The waveform bars follow speech volume and rest as dots during silence.
- [ ] Esc turns the macOS microphone indicator off.
- [ ] A denied permission shows an error and returns to Idle.
- [ ] Reduce Motion shows a single dot that only grows while you speak.

## #6 On-device transcription

- [ ] With networking disabled, a spoken sentence appears as `transcript:` in the log.
- [ ] A locale without on-device recognition shows an error.
- [ ] The request is sent about 750 ms after you stop speaking.
- [ ] Saying nothing returns to Idle after 6 s.
- [ ] A denied speech permission shows an error and returns to Idle.
- [ ] Option+A while speaking sends immediately.

## #7 LLM endpoint (end to end)

Unit tests cover the HTTP adapter against a local fake server. No real request has been made.

- [ ] With a real key, a spoken question logs a reply.
- [ ] The spinner animates while the model thinks, and Esc still works.

## #8 Tool loop and open_url (end to end)

- [ ] With a real key, saying "open github.com" opens the page in the default browser.

## #9 Clipboard tools (end to end)

- [ ] With a real key, "translate my clipboard to French" leaves French text on the clipboard.

## #10 Edit highlighted text

- [ ] "Fix the grammar of what I highlighted" replaces the selection in a native text field (TextEdit).
- [ ] The same works in a browser text field.
- [ ] Without Accessibility access, winny says how to grant it.
- [ ] With nothing highlighted, nothing is pasted.
- [ ] The previous text on the clipboard is back afterwards.
- [ ] Switching apps while the model thinks aborts the paste.

Limitation: only text is restored. An image or file on the clipboard is lost when a selection is copied.

## #11 Spotify

- [ ] "Pause Spotify" and "next song" work after allowing Automation.
- [ ] Without Spotify installed, or with Automation denied, winny explains the problem.

## #18 Answer bubble

The layout was checked with an off-screen render in light appearance. Long text opening at its start was fixed and rechecked with the #19 card.

- [ ] A spoken question shows the answer in the bubble.
- [ ] Showing the bubble and clicking Copy code keeps focus in your app.
- [ ] An answer without code shows no buttons and no empty strip below the text.
- [ ] While winny listens for a reply, the bubble is tinted blue with a breathing waveform and "Listening for your reply"; under Reduce Motion the waveform stays still.
- [ ] After a silence in an open conversation, it shows "Your turn" with a speech bubble until Esc or Option+A.
- [ ] Under Reduce Transparency the waiting bubble has a blue outline instead of a tint.
- [ ] Esc closes it. Option+A closes it and starts a new session.
- [ ] A long answer scrolls.
- [ ] It stays readable in light and dark mode over any background.
- [ ] Reduce Transparency gives a solid background.
- [ ] VoiceOver reads the buttons.

## #19 Shell commands and approval card

Unit tests cover the approval and trust rules, hidden characters, output caps and stopping a command with its children.

- [ ] A multi-step request shows each exact command. Nothing runs before Accept.
- [ ] Return in another app approves nothing.
- [ ] Clicking Accept or Reject keeps focus in your app.
- [ ] Each step's output appears before the next card.
- [ ] A long command shows its start and a visible scroll bar.
- [ ] Reject hides winny and runs none of the remaining steps.
- [ ] Esc stops a running command, such as `sleep 30`.

Accept is ignored for 600 ms after a card appears, so a double click cannot approve the next step.

## #4 HUD and Option+A (running app)

- [ ] Option+A shows the HUD from any app without moving focus or clearing the selection.
- [ ] Esc hides it. While winny is idle, Esc works normally in other apps.

## #12 Esc cancels (running app)

Unit tests cover cancellation of the session, the HTTP request, queued tool calls and shell commands.

- [ ] Esc works in Listening, Thinking, Executing, on a card and on a bubble.
- [ ] Esc behaves normally in other apps while winny is idle.

## #15 Anthropic provider (end to end)

Unit tests cover the mapping. No real request has been made.

- [ ] With `provider = "anthropic"` and a real key, a question and a tool request work.

## #13 Checkmark and chimes (running app)

Unit tests cover the synthesized files and when the completion chime plays. `NSSound` accepts both files. Nobody has listened to them.

- [ ] Wake and completion sound distinct and soft.
- [ ] The wake chime does not appear in the transcript, and your first word is not cut off.
- [ ] The checkmark and the error triangle look clearly different.

## HUD redesign

The HUD is a circle with its own shape per state: a five-bar waveform (listening), three pulsing dots (working), a hand (approval), a speech bubble (answer), a checkmark (done) and a triangle (error). Static light and dark renders were checked off screen, on solid backgrounds in place of Liquid Glass.

- [ ] The bars move smoothly and the dots pulse in the running app.
- [ ] The round Liquid Glass background looks right over your desktop.
- [ ] The HUD appears in the middle of the screen and fades in. A card or answer replaces it, so only one panel shows.

## Settings window

Unit tests cover the spoken request, the file edit and saving. Nobody has seen the window in the running app.

- [ ] Saying "settings", and the word in your language, opens the window in front, with the keyboard in it.
- [ ] Cmd+V pastes into the API key field.
- [ ] Save, Cancel, Esc and an invalid value behave as expected.
- [ ] "Open Spotify settings" does not open winny's window.

## Presentation chosen by the model

Unit tests cover which options are accepted and how the session reacts. Nobody has seen them in the running app.

- [ ] Titles, success, warning and failure marks, and the three widths look right.
- [ ] Suggested answers continue the conversation. Several buttons wrap onto rows without clipping.
- [ ] "Read aloud" speaks, closes the microphone first, and stops on Close, Esc and a new recording.
- [ ] "Search" and "Open" open the browser without taking focus from your app first.
- [ ] A final confirmation closes by itself.

## Buttons chosen by the model

Unit tests cover which buttons are accepted. Nobody has seen them in the running app.

- [ ] An answer with a command gets a faint "Copy" button in the top right corner of the block, and it copies only that code.
- [ ] "Copy …" and "Open …" buttons appear when useful, and Close is always there.

## Continuous conversation

Unit tests cover the turns, ending the conversation and the trust rule across turns. Not tried by voice.

- [ ] After a question, the reply shows "Listening…", and a follow-up is understood in context.
- [ ] "Thanks, bye" and a simple action such as "open github.com" end the conversation.
- [ ] After a silence the reply stays, and Option+A resumes the same conversation.
- [ ] The wake chime before each follow-up is not annoying, and background noise does not send turns.

## Speech language

On the development Mac only de-DE and four English variants support on-device recognition.

- [ ] The settings window lists your languages. Picking another one changes recognition at the next activation.
- [ ] A language added under Keyboard, Dictation appears in the list.

## First launch

- [ ] With no stored key, starting the app opens "Welcome to winny" in front. After saving a key, the next start opens nothing.

## Markdown in answers

Unit tests cover parsing and highlighting. One dark-mode bubble was checked off screen.

- [ ] A real answer with a title, a list and a code block reads well in light and dark mode.
- [ ] A long answer opens at its start and scrolls.

## Reply designs, settings and custom windows

Layout previews: `cargo run --example preview_sheets -- <design> <none|listening|paused> <out.png>` and `cargo run --example preview_settings -- <settings|welcome> <out.png>` draw off-screen, without the glass. `HOME=<scratch> cargo run --example check_window` checks a custom window at run time: it must print `"fetch":"blocked","image":"blocked","still_here":true` and the saved data it was given.

- [ ] "What's the weather" style answers use the figure or headline design when they fit.
- [ ] The settings window opens from "change my API key" and "switch recognition to French", not only from "settings".
- [ ] Tab moves through the settings fields top to bottom; Return saves and Esc cancels.
- [ ] "Make me a pomodoro timer" shows a window without taking focus from your app, and "make it red" changes it live.
- [ ] A checklist window keeps its items after `pkill -x winny` and a restart, and reopens on its own.
- [ ] Closing a window with its close button keeps it closed at the next launch.

## Computer actions

- [ ] "Open Spotify" opens the app; "open YouTube" opens https://www.youtube.com.
- [ ] With a YouTube video playing in a browser, "stop the music" pauses it and "continue" resumes it. If MediaRemote is refused on this macOS, both fall back to the play/pause key: note it here.
- [ ] "Volume to 30", "louder" and "mute" change the volume and say the new level.
- [ ] "Lock my Mac" locks the screen; "dark mode" switches the appearance after the Automation prompt.
- [ ] After each of these, winny hides by itself.

## Streaming, approval keys and opening paths

- [ ] With each provider (responses, openai, anthropic), a long answer appears word by word, and the bubble grows downward without jumping.
- [ ] A streamed answer that ends with a tool call (such as "open Notes") still runs the tool.
- [ ] Return accepts an approval card once it has been on screen for 1.5 s; Return typed in another app works normally when no card is shown.
- [ ] Reject hides winny at once, with no report.
- [ ] "Open the folder Programming in Finder" opens ~/Programming; "open Programming in Visual Studio Code" opens it there.
- [ ] "Make me a timer app" builds a window, not a shell script.
- [ ] A step-by-step answer shows a numbered list whose wrapped lines align under the text.

## Audio while listening and the language list

- [ ] With AirPods connected and music playing through them, talking to winny keeps the music clean: the log says "recording from the built-in microphone".
- [ ] Spotify or Music playing pauses when winny starts listening and resumes when the conversation ends; a player that was paused stays paused.
- [ ] Settings › Language lists the system and dictation languages; those not downloaded say so.
