## Files: a computer's files beside this one's, and the transfers between them

files-region = Files on this computer and { $name }
files-this-mac = This Mac
files-this-pc = This PC
files-this-computer = This Computer
files-list-label = Files on { $name }
files-up = Enclosing folder
files-places = Places
files-back = Back
files-location = Location
files-filter = Filter
files-filter-label = Filter this folder
files-name = Name
files-modified = Modified
files-size = Size

files-reading = Reading { $name }…
files-empty = This folder is empty.
files-no-match = Nothing here matches “{ $filter }”.
files-cant-open = This folder can’t be opened.
files-refresh = Refresh
files-items = { $count ->
    [one] 1 item
   *[other] { $count } items
    }
files-selected = { $selected } of { $count } selected
files-selected-size = { $selected } of { $count } selected · { $size }
files-truncated = Showing the first { $count } items
files-unnamed = { $count ->
    [one] 1 name could not be shown
   *[other] { $count } names could not be shown
    }
files-folder-row = { $name }, folder, modified { $modified }
files-file-row = { $name }, { $size }, modified { $modified }
files-arriving = arriving · { $status }
files-arriving-row = { $name }, arriving, { $status }

files-copy-to = Copy { $count ->
    [one] 1 item
   *[other] { $count } items
    } to { $where }
files-drop-into = Copy { $count ->
    [one] 1 item
   *[other] { $count } items
    } to { $folder }
files-drop-other-side = Drop on the other computer’s side to copy these there
files-drop-unreachable = Some of these can’t be copied: Skywalk can’t reach them on this computer.
files-copy-failed = The copy request couldn’t be completed. Check Transfers for items already submitted.

files-bytes = { $count ->
    [one] 1 byte
   *[other] { $count } bytes
    }
files-today = Today { $time }
files-this-year = { $day } { $month } { $time }
files-date = { $day } { $month } { $year }
files-month = { $month ->
    [1] Jan
    [2] Feb
    [3] Mar
    [4] Apr
    [5] May
    [6] Jun
    [7] Jul
    [8] Aug
    [9] Sep
    [10] Oct
    [11] Nov
   *[12] Dec
    }

files-transfers = Transfers
files-decisions = { $count ->
    [one] 1 needs your decision
   *[other] { $count } need your decision
    }
files-stopped-count = { $count } stopped
files-clear-finished = Clear Finished
files-copying-to = Copying to { $name }
files-copying-from = Copying from { $name }
files-transfer-to = To { $name }
files-transfer-from = From { $name }
files-of-files = { $done } of { $total } files
files-preparing = Checking files…
files-waiting-start = Waiting to start
files-amount = { $done } of { $total }
files-amount-rate = { $done } of { $total } · { $rate }/s · { $left }
files-seconds-left = { $seconds } s left
files-minutes-left = { $minutes } min left
files-trying-again = Trying again: { $reason }
files-exists = { $name } already has “{ $file }”
files-decide = Needs your decision
files-stopped-at-because = Stopped at { $done } of { $total }: { $reason }
files-stopped-because = Stopped: { $reason }
files-stopped-at = Stopped at { $done } of { $total }
files-stopped = Stopped: the connection was lost
files-cancelled = Cancelled
files-failed = Couldn’t copy
files-checked = { $files ->
    [one] 1 file checked, { $size }
   *[other] { $files } files checked, { $size }
    }
files-copied-bytes = { $size } copied
files-reused-bytes = { $size } reused
files-skipped-amount = { $count } skipped ({ $size })
files-skipped-count = { $count } skipped
files-skipped-links = { $count ->
    [one] 1 link skipped
   *[other] { $count } links skipped
    }
files-failed-amount = { $count } failed ({ $size })
files-folders-complete = Folders copied
files-none-copied = No files copied
files-earlier-result = { $files ->
    [one] 1 file copied
   *[other] { $files } files copied
    }
files-skip = Skip
files-keep-both = Keep Both
files-replace = Replace
files-resume = Resume
files-cancel-transfer = Cancel

files-delete-one = Permanently delete “{ $name }” from { $computer }?
files-delete-many = Permanently delete { $count } items from { $computer }?
files-delete-detail = This can’t be undone.
files-delete-folder-detail = Folders are deleted with everything in them. This can’t be undone.
files-delete = Delete
files-cancel = Cancel
files-delete-failed = “{ $name }” couldn’t be deleted.
files-exclusive-rename-unavailable = This drive can’t change “{ $name }” safely. Use the file manager on that computer.
files-rename-stale = “{ $name }” changed while you were renaming it. Check the folder and try again.
files-unproven = This drive can’t confirm “{ $name }” is still the item listed. Look again and retry.
files-unproven-folder-finder = “{ $name }” can’t be { $action ->
    [rename] renamed
    [trash] moved to the Trash
    [recycle] moved to the Recycle Bin
   *[delete] deleted
    } here: this drive can’t confirm what the folder holds. Use Finder instead.
files-unproven-folder-explorer = “{ $name }” can’t be { $action ->
    [rename] renamed
    [trash] moved to the Trash
    [recycle] moved to the Recycle Bin
   *[delete] deleted
    } here: this drive can’t confirm what the folder holds. Use File Explorer instead.
files-unproven-folder-local = “{ $name }” can’t be { $action ->
    [rename] renamed
    [trash] moved to the Trash
    [recycle] moved to the Recycle Bin
   *[delete] deleted
    } here: this drive can’t confirm what the folder holds. Use your file manager instead.
files-unproven-folder-remote = “{ $name }” can’t be { $action ->
    [rename] renamed
    [trash] moved to the Trash
    [recycle] moved to the Recycle Bin
   *[delete] deleted
    } from here: this drive can’t confirm what the folder holds. Someone at { $computer } can do it there.

files-actions = Actions for the selected items
files-open-item = Open
files-rename = Rename
files-rename-label = New name for “{ $name }”
files-new-folder = New Folder
files-untitled-folder = { $system ->
    [macos] untitled folder
    [windows] New folder
   *[other] Untitled Folder
    }
files-move-to-bin = { $bin ->
    [recycle] Move to Recycle Bin
   *[trash] Move to Trash
    }
files-delete-permanently = Delete Permanently…
files-name-empty = A name can’t be empty.
files-name-character = A name can’t contain “{ $character }”.
files-name-reserved = “{ $name }” can’t be used as a name.
files-name-too-long = That name is too long.
files-name-taken = There’s already an item named “{ $name }” here.
files-rename-failed = “{ $name }” couldn’t be renamed.
files-folder-failed = A folder couldn’t be made here.
files-bin-failed = “{ $name }” couldn’t be { $bin ->
    [recycle] moved to the Recycle Bin
   *[trash] moved to the Trash
    }.
files-no-bin-one = “{ $name }” can’t be { $bin ->
    [recycle] moved to the Recycle Bin
   *[trash] moved to the Trash
    }. Delete it permanently?
files-no-bin-many = { $count } items can’t be { $bin ->
    [recycle] moved to the Recycle Bin
   *[trash] moved to the Trash
    }. Delete them permanently?
files-bin-there-one = Move “{ $name }” to the { $bin ->
    [recycle] Recycle Bin
   *[trash] Trash
    } on { $computer }?
files-bin-there-many = Move { $count } items to the { $bin ->
    [recycle] Recycle Bin
   *[trash] Trash
    } on { $computer }?
files-bin-there-detail = Only someone at { $computer } can put { $count ->
    [one] it
   *[other] them
    } back.
files-no-bin-detail = The place they’re in on { $computer } has nowhere to put them back from. Deleting can’t be undone.

files-connecting = Opening { $name }…
files-reconnecting = Reconnecting to { $name }…
files-not-shared-title = { $name } doesn’t share its files.
files-not-shared-help = Someone at { $name } can turn on Files in Skywalk › Access & Security.
files-revoked-title = { $name } stopped sharing its files.
files-unavailable-title = Files on { $name } are unavailable.
files-unavailable-help = Check that the drive is connected and accessible on { $name }, then try again.
files-declined-title = { $name } didn’t allow this computer.
files-declined-help = Ask someone at { $name } before sending another request.
service-busy-title = This service on { $name } is busy.
service-busy-help = Try again when it’s free.
files-unanswered-title = Nobody at { $name } answered.
files-unanswered-help = Someone at { $name } needs to allow this computer. Try again when they’re there.
files-lost-title = The connection to { $name } was lost.
files-lost-help = Transfers keep what has arrived and can resume once it’s back.
files-unsupported-title = { $name } can’t share files.
files-unsupported-help = Update Skywalk on both computers before trying again.
files-failed-title = { $name }’s files couldn’t be opened.
files-try-again = Try again

files-close-title = Transfers with { $name } are still running.
files-close-detail = Closing the tab stops them. They keep what has arrived and resume when you open { $name }’s files again.
files-close-anyway = Close Tab
files-open = Open Files
devices-open-desktop = Open Desktop
devices-card-menu = Actions for { $name }
files-home = Home
files-items-route = { $items } · { $route }
files-connected-directly = connected directly
files-through-relay = through a relay
