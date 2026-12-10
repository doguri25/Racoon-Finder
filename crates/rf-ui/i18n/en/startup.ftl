# The start of the app: when it could not start, when it was started a second time, and when its command line could not be read.

startup-failed = The app couldn't start
startup-no-window = Can't open a window. Check the display or graphics driver settings
# $reason: an error (error-*).
startup-no-app-folders = The folders for the settings and the job journal can't be used: { $reason }
startup-lock-failed = Can't lock the folder of the job journal: { $reason }
startup-already-running = The app is already running. Use the window that opened first.
# Arguments the app does not understand (exit code 2). The argument names are not translated.
startup-usage = Usage: [--select <path>]… [--place home|this-pc|trash|last] [<path>] | --wine
