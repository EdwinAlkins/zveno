# Zveno interface in English. Reference: every text used in the code must be here.

## Settings page

settings-tab-general = General
settings-tab-assistant = AI assistant
settings-tab-calendar = Calendar
settings-tab-privacy = Privacy
settings-language = Application language
settings-language-help = For the interface and AI answers. Your existing notes are not translated. Choose the language spoken in meetings under Audio.
system-default = System
settings = Settings

## Appearance

appearance = Appearance
appearance-help = “System” follows your desktop's light or dark mode.
appearance-light = Light
appearance-dark = Dark

## Start at login

autostart-title = Login
autostart-help = Zveno waits in the top bar and notifies you before meetings. Nothing is recorded without your consent.
autostart-enable = Start Zveno at login, with its window hidden
autostart-failed = Automatic start not changed: { $error }

## Technical log

size-kilobytes = { $size } KB
size-megabytes = { $size } MB
log-title = Technical log
log-help = Helps understand a problem afterwards. It stays on this computer and contains no meeting, note or title text.
log-unavailable = Log unavailable for this run.
log-detail = Level of detail
log-detail-not-saved = Level changed, but not remembered.
log-export = Export diagnostics
log-export-help = Zip archive: log files and system information
log-erase-confirm = Confirm erasure
log-erased = Log erased.
log-erase-failed = Not everything was erased, try again.
keep = Keep
log-erase = Erase all…
log-kept = { $size } · kept { $days } days, { $limit } at most
log-exported = Created: { $path }
log-export-failed = Diagnostics not created: check the free space in the Documents folder.

## Processor or graphics card

speed-estimate = Estimate the gain
speed-measuring = Measuring, about 30 s…
speed-failed = Could not measure: engine unavailable.
decimal-separator = .
speed-result = Processor: { $cpu } s · graphics card: { $gpu } s.
speed-gpu-faster = { $line } The graphics card is about { $times } times faster: turn it on.
speed-gpu-slower = { $line } On this computer the graphics card is not faster: keep using the processor.
local-summaries = Local summaries
use-gpu = Use the graphics card (Vulkan)
speed-estimating = Estimating…
gpu-engine-missing = Vulkan engine missing: see the README to build it.
speed-summary-help = Asks both engines the same fictional question (about 30 s).

## Suggestions during the meeting

live-suggestions-help = Decisions, actions and questions found. Nothing is added to the note without your approval.
live-title = During the meeting
live-help = Zveno picks up decisions, actions and questions during the meeting, on this computer. You approve them in the review. The processor works harder while recording.
live-enable = Suggest decisions and actions live
live-suggestions = { $count ->
    [one] { $count } suggestion
   *[other] { $count } suggestions
} to review

## External provider

provider-key-stored = Key stored in the system keyring.
provider-title = External provider
provider-help = Optional. Address, model and key of an OpenAI-compatible API. Nothing is sent without the consent box and your confirmation of the preview.
provider-refresh = Refresh usage
provider-address = Address
provider-model = Model
provider-key = Key
provider-key-in-keyring = stored in the keyring
provider-store-key = Store key
provider-limit = Monthly limit
provider-limit-help = For reference: summarizing a one-hour meeting reserves 30,000 to 40,000 tokens.
provider-consent = I understand that my data will be shared with the provider I chose.
provider-limit-missing = Choose a limit. At zero, nothing is sent.
provider-usage = This month · { $used } of { $limit } tokens
provider-usage-help = Including { $reserved } reserved and { $uncertain } uncertain. Resets on the 1st of the month (UTC). Estimate: the provider's invoice prevails.
provider-incomplete = HTTPS address and model required.
provider-save = Save settings

## AI agents

agents-paste-command = 1. Paste this command into a terminal.
agents-claude-code-open = 2. Open Claude Code.
agents-check = 3. Type /mcp: “zveno” should be listed.
agents-claude-paste = 1. In Claude, open Settings → Developer → Edit Config, then paste this text into claude_desktop_config.json.
agents-claude-merge = File not empty? Only add “zveno” inside “mcpServers” and keep the rest.
agents-claude-restart = 2. Quit Claude completely, then open it again.
agents-codex-open = 2. Open a new Codex session.
agents-hermes-tools = 2. Keep the four tools it offers.
agents-hermes-open = 3. Open a new Hermes session.
agents-title = AI agents
agents-help = An agent such as Claude, Codex or Hermes can search and read all your notes, summaries and transcripts, without changing anything. What it reads may be sent to its provider. You can turn access off at any time.
agents-enable = Enable MCP (notes and transcripts)
agents-set-up = Set up in an agent…
agents-set-up-title = Set up in an agent
close = Close
copied = Copied
copy = Copy
agents-try = Try: “Summarize my last meeting in Zveno.”

## Telling the participants

consent-message = FYI: I am taking notes of this meeting with a tool that transcribes on my computer. Let me know if you would rather I stop it.
consent-now = Tell the participants
consent-copy = Copy message
consent-stop-reminding = Don't remind me again
consent-title = Tell the participants
consent-help = When a recording starts, Zveno reminds you to tell the participants and offers this message to copy into the meeting chat. It never sends anything itself.
consent-remind = Remind me when a recording starts

## Audio devices

devices-unavailable = Devices unavailable. Check the audio service and pactl, then refresh.
devices-title = Audio devices
devices-help = Test one device at a time. Only the sound level is shown, with no recording or transcription.
refresh = Refresh
devices-recording = Finish the current recording before testing a device.
devices-looking = Looking for devices…
devices-outputs = Speakers and headphones
devices-outputs-help = The meter measures the sound of all applications on this output. To hear it, lower the volume, then choose “Play a sound”.
devices-no-output = No output with a monitor available.
devices-no-microphone = No microphone available.
devices-hide-unplugged = Hide unplugged devices
devices-default = Default  ·{"  "}
devices-input = Input
devices-output = Output
devices-route = { $prefix }{ $route }  ·  no. { $index }
stop = Stop
devices-test = Test
devices-connecting = Connecting…
devices-playing = Playing…
devices-play = Play a sound
devices-waiting = Waiting for a signal…
devices-speak = Speak to check the level.
devices-live-output = Live output level
devices-show-unplugged = { $count ->
    [one] Show { $count } unplugged device
   *[other] Show { $count } unplugged devices
}

## Calendar

calendar-tomorrow = tomorrow{" "}
calendar-error-link = Missing or non-HTTPS link.
calendar-error-fetch = Calendar unreachable for now. Trying again in 10 min.
calendar-error-refused = Google rejected this link. Paste the secret address (…/private-…/basic.ics), not the public one.
calendar-error-too-large = Calendar too large (8 MiB at most). Import an export instead.
calendar-error-format = The link does not return an iCal calendar.
calendar-upcoming = Upcoming meetings
calendar-prepare = Prepare the note for this meeting
calendar-title = Calendar
calendar-help = Paste the “Secret address in iCal format” from Google Calendar (Calendar settings → Integrate calendar). Zveno only reads it, and notifies you 2 minutes before each meeting.
calendar-import-title = Or import an export
calendar-import-help = If your organization disables the secret address: Google Calendar → Settings → Import & export → Export, then choose the downloaded .zip archive. Zveno keeps a private copy. Import again from time to time to see new meetings: those from before the start of the new export are kept until you remove the export.
calendar-none = No calendar connected.
calendar-soon = { $soon ->
    [one] { $soon } meeting
   *[other] { $soon } meetings
} in the next 36 h
calendar-status-link = iCal link · { $count }.
calendar-status-imported-today = Export imported today · { $count }.
calendar-status-imported = Export imported { $days } d ago · { $count }.
calendar-status-imported-old = Export imported { $days } d ago · { $count }. Import again to see new meetings.
calendar-note-title = Meeting notes
calendar-note-help = The date, time and participants are copied to the top of notes prepared from the calendar. They stay on this computer: neither summaries nor questions read this text.
calendar-add-participants = Add participants to the note
calendar-link-stored = A link is stored in the keyring.
calendar-link-remove = Remove link
calendar-import-used = {" "}The imported export is used instead.
calendar-link-store = Store link
calendar-imported = Export imported · { $count ->
    [one] { $count } meeting
   *[other] { $count } meetings
} in the next 36 h
calendar-imported-kept = {" "}· { $count ->
    [one] { $count } past meeting
   *[other] { $count } past meetings
} kept
calendar-import-choosing = Choosing a file…
calendar-import = Import an export…
calendar-import-remove = Remove export
calendar-import-remove-failed = Could not remove the calendar copy.

## Models on this computer

model-processor-too-old = This computer's processor is too old for the local engines (AVX2 required).
model-install = Install the { $name } model
model-install-help = { $size } to download once from Hugging Face ({ $license } license).
model-verifying = Verifying the checksum…
model-downloading-left = { $done } of { $total } · about { $minutes } min left
model-downloading = { $done } of { $total }
model-pause = Pause
model-resume = Resume download
model-download = Download model
model-change = Change…
model-summary-ready = Model installed: local summaries are ready.
model-not-gguf = This file is not a GGUF model.
model-choose-summary = Choose a summary model
model-gguf-files = GGUF model (.gguf)
model-transcription-ready = Model installed: transcription is ready for the next recording.
model-not-whisper = This file is not a Whisper model (ggml).
model-file = Model: { $name }
model-transcription-engine-missing = The transcription engine is missing from this installation. Reinstall Zveno, or build zveno-whisper (README).
model-transcription-help = Your meetings are then transcribed on this computer: the audio goes nowhere.
model-choose-bin = Choose a .bin file…
model-choose-transcription = Choose a transcription model
model-whisper-files = Whisper model (.bin)
model-file-origin = Model: { $name } · { $origin }
model-summary-engine-missing = The summary engine is missing from this installation. Reinstall Zveno, or build zveno-llama (README).
model-summary-help = Summaries, catch-ups and questions are then computed on this computer: nothing is sent elsewhere.
model-choose-gguf = Choose a .gguf file…

## Transcription settings

transcription-use-gpu = Speed up transcription with Vulkan
transcription-spoken-language = Spoken language
transcription-engine-missing-gpu = The zveno-whisper-vk engine is missing next to zveno-whisper. Transcription still works on the processor.
transcription-help = These choices apply to future recordings.
transcription-title = Local transcription
transcription-speed-help = Transcribes the same fictional sentence with both engines (about 30 s).
echo-title = Echo without headphones
echo-classic = Classic
echo-model = Small AI model
echo-off = No processing
echo-help = Removes the participants’ voices, played by the speakers, from your microphone. The small AI model keeps your voice better when you talk at the same time, but computes more. “No processing” keeps the raw sound, to compare. The choice applies to the next recording. Everything stays on this computer.

## Summary template

template-title = Summary template
template-help = Template offered for each new note. For a recurring calendar meeting, Zveno reuses the last template chosen for it.
template-times = Write the time of cited passages in the summary
template-times-help = Applies to future summaries. Sources stay available in the review panel.
