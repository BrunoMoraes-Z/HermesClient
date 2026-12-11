# hermes-auth — en-US

## Login steps
auth-step-browser = Browser
auth-step-xbox-live = Xbox Live
auth-step-minecraft = Minecraft
auth-step-profile = Profile
auth-step-done = Done

## Error titles
auth-title-xbox = Could not sign in to Xbox Live
auth-title-network = Connection failed
auth-title-session-expired = Session expired
auth-title-microsoft-unavailable = Microsoft login unavailable
auth-title-no-profile = Java profile not found
auth-title-no-game = Game not found on this account
auth-title-skin = Invalid skin
auth-title-generic = Account error

## Errors
auth-microsoft-unavailable = Microsoft login is unavailable in this build.
auth-cancelled = Login cancelled.
auth-random-failed = The system could not generate secure random numbers. Restart the launcher and try again.
auth-login-timeout = The browser login took too long. Try again.
auth-loopback-failed = Could not start the local login server. Check your firewall or antivirus, or use "Sign in on another device".
auth-oauth-error = Microsoft refused the login ({ $code }). Try again.
auth-access-denied = You declined access on the Microsoft page.
auth-device-code-expired = The login code expired. Generate a new code and try again.
auth-relogin-required = The session for this account expired or was revoked. Sign in with your Microsoft account again.
auth-xsts-banned = This Microsoft account was suspended from Xbox services and cannot play Minecraft.
auth-xsts-no-xbox-account = Your Microsoft account does not have an Xbox profile yet. Create one for free at xbox.com and try again.
auth-xsts-country-unavailable = Xbox Live is not available in your account's country/region.
auth-xsts-age-verification = The account's age must be verified on the Xbox website before playing.
auth-xsts-child-not-in-family = Accounts of minors must be added to a Microsoft Family group by an adult, who must also allow multiplayer games.
auth-xsts-transient = Temporary failure signing in to Xbox. Try again.
auth-xsts-unknown = Xbox Live refused the login for this account (error { $xerr }).
auth-app-not-approved = This build of Hermes is not authorized to use the Minecraft API yet (client ID pending Mojang approval).
auth-rate-limited = Too many login attempts in a row. Wait a few minutes and try again.
auth-no-game = This Microsoft account does not own Minecraft: Java Edition.
auth-no-profile = The account owns the game but has no Java profile yet. Open minecraft.net or the official launcher once to choose your player name.
auth-invalid-offline-name = Invalid player name: use 3 to 16 characters among letters, numbers and _.
auth-offline-not-allowed = Offline accounts require at least one Microsoft account that owns Minecraft.
auth-account-not-found = Account not found.
auth-not-microsoft = This action requires a Microsoft account.
auth-skin-too-large = The skin file is { $size-kb } KB; the maximum is { $max-kb } KB.
auth-skin-not-png = The file is not a PNG image.
auth-skin-corrupt = The PNG file is damaged or incomplete.
auth-skin-animated = Animated PNGs are not accepted as skins.
auth-skin-bad-dimensions = The skin must be 64×64 or 64×32 pixels (this one is { $width }×{ $height }).
auth-skin-bad-url = The skin URL must start with http:// or https://.
auth-skin-rejected = The Minecraft servers rejected this skin.
auth-skin-url-invalid = This is not a valid web address. Paste the full link to the skin's PNG file.
auth-skin-url-timeout = { $host } did not answer within { $seconds } seconds. Check your connection or try again later.
auth-skin-url-unreachable = Could not reach { $host }. Check the address and your internet connection.
auth-skin-url-blocked = { $host } refused the download (HTTP { $status }). The site may require a login or a captcha: open the link in your browser, save the PNG and use "Add skin to library" instead.
auth-skin-url-not-found = { $host } has no file at this address (HTTP 404). Check the link.
auth-skin-url-http = { $host } could not deliver the file (HTTP { $status }). Try again later.
auth-skin-url-web-page = { $host } returned a web page, not an image. Use the direct link to the PNG (right-click the skin image → Copy image address).
auth-skin-url-too-large = The file at this address is far larger than a skin (the maximum is { $max-kb } KB).
auth-skin-url-cancelled = Download cancelled.
auth-cape-not-owned = This cape does not belong to this account.
auth-invalid-texture = A skin or cape image from the Minecraft servers is invalid.
auth-invalid-response = Unexpected response from the Microsoft/Mojang servers. Try again later.
auth-network = Could not reach the Microsoft/Mojang servers. Check your internet connection and try again.
auth-store-failed = Could not save the account list.
auth-token-store-failed = Could not access the system credential vault.

## Loopback page (shown in the browser after login)
auth-loopback-page-title = Hermes Client
auth-loopback-success-heading = Login complete
auth-loopback-success-body = You can close this tab and go back to Hermes Client.
auth-loopback-failure-heading = Login failed
auth-loopback-failure-body = Go back to Hermes Client and try again.
auth-loopback-not-found = Page not found.
auth-loopback-bad-request = Invalid request.
