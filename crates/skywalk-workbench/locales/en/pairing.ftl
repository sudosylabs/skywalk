## Pairing computers with an invitation file

pair-title = Pair a computer
pair-choose-help = One computer makes an invitation; the other opens it. Do this on both computers.
pair-cancel = Cancel
pair-open = Open an invitation…
pair-invite = Invite
pair-accept-connections = Accept connections
pair-invitation-title = Invite another computer
pair-creating = Making an invitation…
pair-close = Close
pair-file-unsaved = Not saved yet
pair-save = Save…
pair-invitation-help = Send the file to the other person, then read them these digits. Keep VniLink open.
pair-approve-title = Approve the computer asking?
pair-approve-help = A computer opened your invitation. Type the six digits shown on it; approve only if they match.
pair-code-input = Code shown on the other computer
pair-reject = Reject
pair-approving = Approving…
pair-approve = Approve
pair-enter-title = Enter their code
pair-pairing = Pairing…
pair-submit = Pair
pair-retry = Try again
pair-confirm-title = Confirm on the other computer
pair-confirm-help = Read these digits to the other person so they can approve this computer.
pair-waiting = Waiting for them to approve this computer…
pair-connecting = Connecting to the other computer…
pair-paired-help = It can use only what Access & Security shares. Unless unattended access is on, this computer asks before a new session.
pair-done = Done
pair-expired = Invitation expired
pair-closed = Invitation closed
pair-expired-help = Its time ran out before the other computer was approved.
pair-closed-help = Too many wrong digits were typed, so it no longer lets a computer ask.
pair-new-invitation = New invitation
pair-tries = { $count ->
    [one] 1 try left, then the invitation closes
   *[other] { $count } tries left, then the invitation closes
    }
# $file (String) - The invitation file name as shown by the file picker.
pair-enter-help = Ask the person who made { $file } for the six digits on their screen.
# $name (String) - The paired computer’s display name.
pair-paired = { $name } is paired
# $digits (String) - Six literal digits separated by spaces for reading aloud. Preserve their order.
pair-spoken-code = This computer's code: { $digits }
# $time (String) - Countdown in minutes and zero-padded seconds.
pair-time-left = { $time } left
pair-error-not-hosting = To invite another computer, this one must accept connections.
pair-error-wrong-digits = Those digits do not match. Check them with the other person.
pair-error-rejected = You turned that computer away. It can ask again while this invitation lasts.
pair-error-stopped-waiting = The other computer stopped waiting. It asks again while this invitation lasts.
pair-error-turned-away = The other computer did not let this one in. Check it accepts connections and that the digits were typed there, then try again.
pair-error-not-saved = The invitation could not be saved. Choose another place.
pair-error-invalid-file = That file is not a VniLink invitation. Choose the .skywalk file the other computer saved.
pair-error-file-expired = That invitation has expired. If it was just created, check the date and time on both computers. Then request a new invitation.
pair-error-clock-mismatch = This invitation expires too far in the future. Check the date and time on both computers, then request a new invitation.
pair-error-own-invitation = That invitation is this computer's own. Open it on the other computer.
pair-error-already-used = That invitation was already used. Ask the other person to make a new one.
pair-error-failed = Pairing failed. Try again.
pair-file-open = Open
pair-file-default = VniLink invitation
pair-reveal-mac = Show in Finder
pair-reveal-windows = Show in File Explorer
pair-reveal-linux = Show in folder
pair-empty-title = Bring your computers together
pair-empty-help = Pair this computer with another to see it here. One of them makes an invitation; the other opens it.
pair-menu-start = Pair a Computer…
pair-menu-open = Open Invitation…
