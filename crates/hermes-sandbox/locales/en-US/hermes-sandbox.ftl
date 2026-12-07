# hermes-sandbox — en-US

sandbox-event-process-created = Game process started (PID { $pid }).
sandbox-event-child-process-blocked = The game tried to start another program and the sandbox blocked it.
sandbox-event-process-exited = Process { $pid } exited.
sandbox-event-abnormal-exit = Process { $pid } crashed.
sandbox-event-memory-limit = The game hit the instance memory limit (PID { $pid }).
sandbox-event-all-exited = The game has closed.
sandbox-event-other = Sandbox event { $code } (PID { $pid }).

sandbox-error-invalid-plan = The launch configuration is invalid: { $detail }
sandbox-error-unsupported = This sandbox feature is not available yet: { $detail }
sandbox-error-command-line-too-long = The game command line is too long ({ $length } characters).
sandbox-error-os = A system call failed while preparing the sandbox ({ $operation }, { $code }).
sandbox-error-acl = Could not grant the sandbox access to { $path } ({ $code }).
sandbox-error-appcontainer = The game could not run inside the isolated container (stage: { $stage }, code { $code }). You can try a less strict sandbox level for this instance.
sandbox-error-io = Input/output error in the sandbox: { $detail }
