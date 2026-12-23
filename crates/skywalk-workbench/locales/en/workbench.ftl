## Menu

menu-settings = Settings…
menu-services = Services
menu-hide-skywalk = Hide { $name }
menu-hide-others = Hide Others
menu-show-all = Show All
menu-quit-skywalk = Quit { $name }
menu-file = File
menu-close-tab = Close Tab
menu-edit = Edit
menu-undo = Undo
menu-redo = Redo
menu-cut = Cut
menu-copy = Copy
menu-paste = Paste
menu-select-all = Select All
menu-view = View
menu-toggle-full-screen = Toggle Full Screen
menu-window = Window
menu-minimize = Minimize
menu-zoom = Zoom
menu-help = Help
menu-export-diagnostics = Export Diagnostics…
menu-open-logs-folder = Open Logs Folder

## Home

home-settings = Settings
home-home-navigation = Home navigation
home-home = Home
home-starting = Starting…
home-unavailable = Unavailable
home-accepting-connections = Accepting connections
home-starting-to-accept-connections = Starting to accept connections…
home-stopping = Stopping…
home-not-accepting-connections = Not accepting connections
home-accept-connections = Accept connections
home-in-use = { $name } is using this computer

## Tabs

tabs-close-title = Close { $title }
tabs-open-views = Open views
tabs-service = { $name }, { $service }
# What a computer's tab shows, written after its name when two tabs share it.
tabs-desktop = Desktop
tabs-files = Files
tabs-terminal = Terminal
tabs-camera = Camera
tabs-minimize = Minimize
tabs-restore = Restore
tabs-maximize = Maximize
tabs-close = Close

## Consent

consent-request = Allow { $name } to use this computer?
consent-help = It asks to use what this computer shares. Unless you allow it, it is declined.
consent-decline = Decline
consent-allow = Allow
home-unbuilt = This page is not built in the GPUI workbench yet.

host-restart = { $name } requested a restart in { $seconds } s.
host-shutdown = { $name } requested shutdown in { $seconds } s.
host-lock = { $name } requested a lock.
host-cancel = Cancel
host-cancel-too-late = The cancellation arrived too late. The system action may already be running.
host-action-ended = The system action had already failed or been refused.
host-action-failed = Skywalk could not confirm the action. Check the current connection and try again.
host-disconnect = Disconnect
host-disconnect-peer = Disconnect { $name }
host-cancel-restart = Cancel the restart requested by { $name }
host-cancel-shutdown = Cancel the shutdown requested by { $name }
host-cancel-lock = Cancel the lock requested by { $name }
host-allow-peer = Allow { $name } to use this computer
host-decline-peer = Decline the request from { $name }
host-activity = Requests from paired computers
devices-forget = Forget computer…
devices-forget-title = Forget { $name }?
devices-forget-help = This ends the connection and removes all access. To connect again, pair the computers again.
devices-forget-confirm = Forget
host-microphone = Microphone
host-system-audio = System audio
host-system-actions = System actions
host-screen-preview = Screen preview

## The tray (menu bar) icon's menu

tray-ready = Ready for paired computers
tray-connected = { $count ->
    [one] 1 computer connected
   *[other] { $count } computers connected
}
tray-accept = Accept Connections
tray-stop-accepting = Stop Accepting Connections
tray-open = Open { $name }
