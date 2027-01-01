//! Bounded fixed local command output and process group lifetime, Linux only.
use std::{io::Read,process::{Command,Stdio},time::{Duration,Instant},thread};
// Bound the complete trusted local command tree and stdout concurrently. A shell
// can exit while a descendant retains its pipe; never unconditionally read_to_end.
// Linux poll/kill are stable across the supported ARM64 and MIPSEL ABIs.
pub(super) fn capture(command:Command,limit:Duration,max_bytes:usize)->Option<Vec<u8>>{capture_with_stdin(command,Stdio::null(),limit,max_bytes)}
pub(super) fn capture_with_stdin(mut command:Command,stdin:Stdio,limit:Duration,max_bytes:usize)->Option<Vec<u8>>{
    use std::{os::{fd::AsRawFd,unix::process::CommandExt},ffi::{c_int,c_short,c_ulong}};
    #[repr(C)] struct PollFd{fd:c_int,events:c_short,revents:c_short}
    extern "C"{fn poll(fds:*mut PollFd,nfds:c_ulong,timeout:c_int)->c_int;fn kill(pid:c_int,sig:c_int)->c_int;}
    const POLLIN:c_short=1;const POLLERR:c_short=8;const POLLHUP:c_short=16;const POLLNVAL:c_short=32;
    let mut child=command.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).spawn().ok()?;
    let pid=child.id() as c_int;let deadline=Instant::now()+limit;
    let mut stdout=child.stdout.take().expect("piped stdout");
    let mut bytes=Vec::new();let mut buf=[0u8;4096];let mut eof=false;let mut reaped=false;
    let result=loop{
        if Instant::now()>=deadline{break None}
        if eof{
            match child.try_wait(){Ok(Some(status))=>{reaped=true;break if status.success(){Some(bytes)}else{None}},Ok(None)=>thread::sleep(Duration::from_millis(5)),Err(_)=>break None}
            continue
        }
        let mut fd=PollFd{fd:stdout.as_raw_fd(),events:POLLIN,revents:0};
        let n=unsafe{poll(&mut fd,1,5)};
        if n<0{if std::io::Error::last_os_error().kind()==std::io::ErrorKind::Interrupted{continue}break None}
        if n==0{continue}
        if fd.revents&(POLLERR|POLLNVAL)!=0{break None}
        if fd.revents&(POLLIN|POLLHUP)!=0{
            match stdout.read(&mut buf){Ok(0)=>eof=true,Ok(n)=>{if bytes.len()+n>max_bytes{break None}bytes.extend_from_slice(&buf[..n]);},Err(e) if e.kind()==std::io::ErrorKind::Interrupted=>continue,Err(_)=>break None}
        }
    };
    if result.is_none()&&!reaped{
        // Negative PID is exactly the private child process group, never the
        // monitor's group or arbitrary processes. Child status is reaped only
        // after stdout EOF, retaining the group ID during timeout cancellation.
        unsafe{kill(-pid,9);};let _=child.wait();
    }
    result
}
