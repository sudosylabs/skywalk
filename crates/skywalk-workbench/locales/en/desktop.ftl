## Desktop

desktop-keys-back = Keys and the pointer are back on this computer.
desktop-disconnected-title = Disconnected from { $name }.
desktop-connect-again = Connect again
desktop-host-ended-title = { $name } ended the connection.
desktop-host-quit-title = Skywalk quit on { $name }.
desktop-host-quit-help = Try again once Skywalk is open on { $name }.
desktop-try-again = Try again
desktop-revoked-title = { $name } no longer shares its screen with this computer.
desktop-revoked-help = Ask someone at { $name } to turn screen sharing back on in Access & Security before trying again.
desktop-not-shared-title = { $name } doesn’t share its screen with this computer.
desktop-not-shared-help = Someone at { $name } needs to turn on screen sharing in Access & Security.
desktop-approval-required-title = { $name } needs to approve this computer.
desktop-approval-required-help = Try again when someone at { $name } can approve the connection.
desktop-declined-title = { $name } declined this computer.
desktop-declined-help = Ask someone at { $name } before sending another request.
desktop-unanswered-title = Nobody at { $name } answered.
desktop-unanswered-help = Someone at { $name } needs to allow this computer. Try again when they’re there.
desktop-busy-title = Another computer is using { $name }.
desktop-busy-help = Try again once it has disconnected.
desktop-host-permission-title = { $name } hasn’t allowed Skywalk to share its screen
desktop-host-permission-help = Someone at { $name } needs to allow Skywalk to record the screen in its system settings. Then try again.
desktop-unavailable-title = The screen on { $name } is unavailable.
desktop-unavailable-help = Check that { $name } has an active display and can share it, then try again.
desktop-unsupported-title = These versions of Skywalk can’t share the screen on { $name }.
desktop-unsupported-help = Update Skywalk on both computers before trying again.
desktop-display-gone-title = The display shown from { $name } went away.
desktop-display-gone-help = Try again to show another display.
desktop-host-failed-title = { $name } couldn’t send its screen.
desktop-host-failed-help = Try again. If it happens again, restart Skywalk on { $name }.
desktop-lost-title = The connection to { $name } was lost.
desktop-unreachable-title = Skywalk couldn’t reach { $name }.
desktop-unreachable-help = Check that { $name } is on and Skywalk is open there, then try again.
desktop-not-paired-title = { $name } isn’t paired with this computer anymore.
desktop-not-paired-help = Pair the two computers again to connect.
desktop-engine-closed-title = Skywalk’s connection engine isn’t running.
desktop-engine-closed-help = Restart Skywalk, then try again.
desktop-failed-title = Something went wrong showing { $name }.
desktop-system-refused-title = { $name }’s system didn’t allow this.
desktop-system-refused-help = Someone at { $name } can allow Skywalk in its privacy settings, then try again.
desktop-failed-help = Try again. If it happens again, the log says what went wrong.
desktop-connecting = Connecting to { $name }…
desktop-connecting-help = This can take a few seconds.
desktop-close-tab = Close tab
desktop-cancel = Cancel
desktop-waiting = Waiting for { $name }
desktop-reconnecting = Reconnecting to { $name }…
desktop-disconnect = Disconnect
desktop-reconnecting-help = The connection dropped. Keys and the pointer stay here until it’s back.
desktop-shut-down = Shut Down
desktop-restart = Restart
desktop-confirm-power = Restart or shut down { $name }?
desktop-waiting-help = Someone at { $name } needs to approve this request before it expires.
desktop-confirm-power-help = Anything unsaved there may be lost. Someone at { $name } is told first and can cancel.
desktop-typing-save-failed = The typing setting wasn’t saved: { $message }

picture-network-pressure = Lowered for the network
picture-encoder-pressure = Lowered: { $name } is behind
picture-recovering = Improving
picture-limit-setting = At your bandwidth limit
picture-limit-relay = Limited by the relay
picture-limit-network = Limited by the network
picture-limit-encoder = Limited by { $name }
picture-limit-receiver = Limited by this computer
picture-link-blackout = No picture from { $name }
picture-relay-backlog = Relayed connection is delayed
picture-link-congestion = Slow network: lowered quality
picture-link-loss = Network is losing data
picture-host-secure-desktop = { $name } is on a sign-in or admin prompt
picture-encoder-slow = { $name } can’t encode fast enough
picture-decoder-slow = This computer can’t decode fast enough
picture-decoder-recovering = Picture recovering from a decoding error
picture-encoder-software = { $name } is encoding in software
picture-decoder-software = This computer is decoding in software
picture-relay-path = Connected through a relay
picture-receiver-pressure = Lowered: this computer is behind
picture-unknown = Unknown
picture-software = software
picture-hardware = hardware
picture-path = Path
picture-relayed = Through a relay
picture-direct = Direct
picture-rate = Frame rate
picture-round-trip = Round trip
picture-bandwidth = Bandwidth
picture-codec = Codec
picture-quality = Quality
picture-fps = { $value } fps
picture-rtt = { $value } ms
picture-decoder = { $codec } · { $decoder }
picture-mbps = { $value } Mb/s
picture-kbps = { $value } kb/s

system-privacy-on = The screen on { $name } is blank and its keyboard and mouse are blocked.
system-privacy-screen = The screen on { $name } is blank. Its keyboard and mouse still work.
system-privacy-input = The keyboard and mouse on { $name } are blocked. Its screen is still visible.
system-privacy-unknown = Privacy on { $name } could not be confirmed. Assume its screen is visible and its keyboard and mouse work.
system-privacy-release = Try to turn off privacy mode
system-privacy-off = Privacy mode off.
system-privacy-denied = { $name } doesn’t let this computer use privacy mode.
system-privacy-unsupported = { $name } can’t blank its screen.
system-privacy-failed = Privacy mode couldn’t be changed.
# $count (Number)
system-scheduled =
    { $action ->
        [lock] { $name } will lock in { $count } seconds. Someone there can cancel it.
        [restart] { $name } will restart in { $count } seconds. Someone there can cancel it.
       *[shutdown] { $name } will shut down in { $count } seconds. Someone there can cancel it.
    }
system-refused =
    { $action ->
        [lock] Someone at { $name } refused to lock it.
        [restart] Someone at { $name } refused to restart it.
       *[shutdown] Someone at { $name } refused to shut down it.
    }
system-cancelled =
    { $action ->
        [lock] The lock of { $name } was cancelled.
        [restart] The restart of { $name } was cancelled.
       *[shutdown] The shut down of { $name } was cancelled.
    }
system-failed =
    { $action ->
        [lock] { $name } couldn’t lock.
        [restart] { $name } couldn’t restart.
       *[shutdown] { $name } couldn’t shut down.
    }
system-failed-detail =
    { $action ->
        [lock] { $name } couldn’t lock: { $detail }
        [restart] { $name } couldn’t restart: { $detail }
       *[shutdown] { $name } couldn’t shut down: { $detail }
    }
system-executed =
    { $action ->
        [lock] { $name } is locked.
        [restart] { $name } is restarting.
       *[shutdown] { $name } is shutting down.
    }
system-denied =
    { $action ->
        [lock] { $name } doesn’t let this computer lock it.
        [restart] { $name } doesn’t let this computer restart it.
       *[shutdown] { $name } doesn’t let this computer shut down it.
    }
system-unsupported =
    { $action ->
        [lock] { $name } can’t be locked from here.
        [restart] { $name } can’t be restarted from here.
       *[shutdown] { $name } can’t be shut down from here.
    }
system-unavailable =
    { $action ->
        [lock] { $name } couldn’t be locked.
        [restart] { $name } couldn’t be restarted.
       *[shutdown] { $name } couldn’t be shut down.
    }

remote-display-label = Display
remote-more-label = More
remote-hide-details = Hide Picture Details
remote-show-details = Show Picture Details
remote-unmute = Unmute Sound
remote-mute = Mute Sound
remote-swap = Swap Control and Command
remote-lock = Lock Screen
remote-power-menu = Restart or Shut Down…
remote-sound-label = Sound
remote-exit-fullscreen = Exit Full Screen
remote-fullscreen = Full Screen
remote-picture-details = Picture details
remote-display-number = Display { $number }
remote-controlling = Controlling { $name }
remote-viewing = Viewing { $name } · keys and the pointer stay here
remote-session = Session with { $name }
remote-condition-details = { $condition }. Show picture details
remote-composing = Composing “{ $text }”
remote-swapped-mac = { $mode } · ⌘ is Control there
remote-swapped-other = { $mode } · Ctrl is ⌘ there
remote-release-mac = ⌃⌥Esc for the session bar
remote-release-other = Ctrl+Alt+Home for the session bar

clipboard-send = Send Clipboard Text
clipboard-send-to = Send clipboard text to { $name }
clipboard-copy-from = Copy Text from { $name }
clipboard-empty = There’s no text to copy.
clipboard-too-large = Select less text. Clipboard sharing is limited to 256 KiB.
clipboard-denied = Clipboard sharing is off on the host.
clipboard-failed = Couldn’t share clipboard text. Try again.
clipboard-sent = Clipboard text sent.
clipboard-copied = Text copied to your clipboard.
clipboard-received = { $name } sent text. Choose Copy Text from { $name } in the More menu to copy it.
