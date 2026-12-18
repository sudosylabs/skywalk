# $short (String) - First eight characters of an unnamed computer’s identifier.
device-unnamed = Computer { $short }

## Devices

devices-offline-count = { $count ->
    [one] Your paired computer is offline. It may be asleep, off, or not running VniLink.
   *[other] Your { $count } paired computers are offline. They may be asleep, off, or not running VniLink.
    }
devices-loading-computers = Loading computers…
devices-devices = Devices
devices-show = Show
devices-all = All
devices-online = Online
devices-devices-unavailable = Devices unavailable
devices-locked-mac = VniLink keeps its key in your keychain, which is locked. Unlock it, then restart VniLink.
devices-locked-windows = VniLink keeps its key in Windows Credential Manager, which can’t be opened from this sign-in. Sign out of Windows, sign in again, then open VniLink.
devices-locked-linux = VniLink keeps its key in your login keyring, which is locked. Unlock it, then restart VniLink.
devices-unreadable = This computer's VniLink data was found but cannot be read. Restart VniLink to try again.
devices-engine-failed = Unable to read devices from the connection engine. Restart VniLink to try again.
devices-restart-skywalk = Restart VniLink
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
devices-presence-pending-help = Its person has not allowed this computer yet.
devices-presence-disabled-help = Its person turned off connections to it.
devices-presence-offline-help = It may be asleep, off, or not running VniLink.
devices-card-label = { $name }, { $status }
