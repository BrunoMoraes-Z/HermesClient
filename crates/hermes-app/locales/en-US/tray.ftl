# Settings → Behavior and the system tray (notification area).

settings-behavior = Behavior
settings-behavior-subtitle = What happens when you close the launcher window.
settings-behavior-window = Window
settings-behavior-tray = Minimize to system tray on close
settings-behavior-tray-desc = The close button hides Hermes Client to the notification area. Click the tray icon to bring the window back; right-click it to play, switch accounts or quit.
settings-behavior-tray-unsupported = The system tray is not available on this platform yet.
settings-behavior-games = Running games keep running
settings-behavior-games-desc = Closing the window never stops a game. Hermes Client stays in the background until the last game exits; opening it again brings the window back.

tray-open = Open Hermes Client
tray-play = Play
tray-more = More…
tray-no-instances = No instances
tray-instance-running = { $name } (running)
tray-account = Account
tray-account-offline = { $name } (offline)
tray-no-accounts = No accounts
tray-stop = Stop { $name }
tray-quit = Quit
tray-tooltip-playing = Playing { $name }
tray-quit-confirm = { $count ->
    [one] { $games } is running. Quitting Hermes Client stops it. Quit anyway?
   *[other] { $count } games are running ({ $games }). Quitting Hermes Client stops them. Quit anyway?
}
