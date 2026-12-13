# process-guard

Windows process-tree ownership for Meerkat runtime probes and both Agent SDKs.
`Job::spawn` creates a suspended, hidden-console child, assigns it to an unnamed,
non-inheritable Job with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, and resumes its
initial thread. Assignment failure aborts startup. The Job does not permit breakaway.

The owner retains the Job until its child exits, then terminates descendants before
waiting on inherited stdout/stderr. Dropping the owner or terminating the host closes
the Job handle and kills any remaining descendants. No PID-based tree killing or
shell wrapper is involved. Unix process-group behavior remains in the SDKs.

Tests launch real Windows children to cover explicit termination, owner cancellation,
leader exit before descendants and host termination. Stable Rust does not expose the
initial thread handle, so startup finds the suspended child's thread through ToolHelp.
