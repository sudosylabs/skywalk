# $short (String) - First eight characters of an unnamed computer’s identifier.
device-unnamed = Computer { $short }

## Devices

devices-offline-count = { $count ->
    [one] Your paired computer is offline. It may be asleep, off, or not running Skywalk.
   *[other] Your { $count } paired computers are offline. They may be asleep, off, or not running Skywalk.
    }
devices-loading-computers = Loading computers…
devices-devices = Devices
devices-show = Show
devices-all = All
devices-online = Online
devices-devices-unavailable = Devices unavailable
devices-locked-mac = Skywalk keeps its key in your keychain, which is locked. Unlock it, then restart Skywalk.
devices-locked-windows = Skywalk keeps its key in Windows Credential Manager, which can’t be opened from this sign-in. Sign out of Windows, sign in again, then open Skywalk.
devices-locked-linux = Skywalk keeps its key in your login keyring, which is locked. Unlock it, then restart Skywalk.
devices-unreadable = This computer's Skywalk data was found but cannot be read. Restart Skywalk to try again.
devices-engine-failed = Unable to read devices from the connection engine. Restart Skywalk to try again.
devices-restart-skywalk = Restart Skywalk
devices-no-computers-online = No computers online
devices-show-all = Show all
devices-loading-screen = Loading screen…
devices-no-picture = No picture of its screen yet

## Presence

devices-presence-connected = Connected
devices-presence-connecting = Connecting…
devices-presence-reconnecting = Reconnecting…
devices-presence-waiting-to-be-allowed = Waiting to be allowed
devices-presence-not-accepting-connections = Not accepting connections
devices-presence-offline = Offline
devices-presence-pending-help = Someone there hasn’t allowed this computer yet.
devices-presence-disabled-help = Someone there turned off connections to it.
devices-presence-offline-help = It may be asleep, off, or not running Skywalk.
devices-card-label = { $name }, { $status }
