use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::{oneshot, watch};
use tracing::{debug, error, info, warn};
use vesper_protocol::{
    PROTOCOL_VERSION, Request, RequestEnvelope, ResponseEnvelope, decode_line, encode_line,
};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::SetEvent;

fn signal_wake(wake_event_raw: usize) {
    if wake_event_raw != 0 {
        let _ = unsafe { SetEvent(HANDLE(wake_event_raw as *mut _)) };
    }
}

/// Envelope sent from the async Tokio IPC server to the daemon's Win32 main thread.
pub struct IpcCommand {
    pub request: Request,
    pub reply: oneshot::Sender<ResponseEnvelope>,
}

/// Start the Windows Named Pipe IPC server (and optional `Ctrl+C` signal handler) inside a
/// single `current_thread` Tokio runtime thread.
///
/// Signals `wake_event_raw` whenever a new IPC command arrives or `Ctrl+C` triggers so the
/// daemon's Win32 main thread wakes immediately from `MsgWaitForMultipleObjectsEx`.
///
/// Returns `(command_receiver, shutdown_sender, join_handle)`.
pub fn start_ipc_server(
    pipe_full_path: String,
    wake_event_raw: usize,
    ctrlc_stop: Option<Arc<AtomicBool>>,
) -> anyhow::Result<(
    mpsc::Receiver<IpcCommand>,
    watch::Sender<bool>,
    std::thread::JoinHandle<()>,
)> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<IpcCommand>();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

    let handle = std::thread::Builder::new()
        .name("vesper-ipc-runtime".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ready_tx.send(Err(format!("failed to create tokio runtime: {err}")));
                    return;
                }
            };

            rt.block_on(async move {
                if let Err(err) = run_pipe_loop(
                    pipe_full_path,
                    cmd_tx,
                    shutdown_rx,
                    ready_tx,
                    wake_event_raw,
                    ctrlc_stop,
                )
                .await
                {
                    error!(error = %err, "IPC server terminated with error");
                }
            });
        })?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok((cmd_rx, shutdown_tx, handle)),
        Ok(Err(msg)) => anyhow::bail!(msg),
        Err(err) => anyhow::bail!("IPC server thread exited before ready: {err}"),
    }
}

async fn run_pipe_loop(
    pipe_path: String,
    cmd_tx: mpsc::Sender<IpcCommand>,
    mut shutdown_rx: watch::Receiver<bool>,
    ready_tx: mpsc::Sender<Result<(), String>>,
    wake_event_raw: usize,
    ctrlc_stop: Option<Arc<AtomicBool>>,
) -> anyhow::Result<()> {
    let mut server = match ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .create(&pipe_path)
    {
        Ok(s) => {
            let _ = ready_tx.send(Ok(()));
            info!(pipe = %pipe_path, "Named Pipe IPC server listening");
            s
        }
        Err(err) => {
            let msg = format!("failed to create Named Pipe '{pipe_path}': {err}");
            let _ = ready_tx.send(Err(msg.clone()));
            anyhow::bail!(msg);
        }
    };

    if let Some(stop_flag) = ctrlc_stop {
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                info!("received Ctrl+C; initiating clean shutdown");
                stop_flag.store(true, Ordering::SeqCst);
                signal_wake(wake_event_raw);
            }
        });
    }

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    info!("Named Pipe IPC server shutting down");
                    break;
                }
            }
            connect_res = server.connect() => {
                match connect_res {
                    Ok(()) => {
                        let connected = server;
                        server = ServerOptions::new()
                            .reject_remote_clients(true)
                            .create(&pipe_path)?;
                        let tx = cmd_tx.clone();
                        tokio::spawn(async move {
                            handle_client(connected, tx, wake_event_raw).await;
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "Named Pipe accept failed");
                    }
                }
            }
        }
    }

    Ok(())
}

async fn handle_client(
    pipe: NamedPipeServer,
    cmd_tx: mpsc::Sender<IpcCommand>,
    wake_event_raw: usize,
) {
    let (read_half, mut write_half) = tokio::io::split(pipe);
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break, // EOF
            Ok(_) => {
                let response = match decode_line::<RequestEnvelope>(&line) {
                    Ok(env) if env.version != PROTOCOL_VERSION => ResponseEnvelope::error(
                        "protocol_version_mismatch",
                        format!(
                            "daemon speaks protocol v{}, client sent v{}",
                            PROTOCOL_VERSION, env.version
                        ),
                    ),
                    Ok(env) => {
                        debug!(request = ?env.request, "received IPC request");
                        let (reply_tx, reply_rx) = oneshot::channel();
                        if cmd_tx
                            .send(IpcCommand {
                                request: env.request,
                                reply: reply_tx,
                            })
                            .is_err()
                        {
                            ResponseEnvelope::error("daemon_stopping", "daemon is shutting down")
                        } else {
                            signal_wake(wake_event_raw);
                            match reply_rx.await {
                                Ok(resp) => resp,
                                Err(_) => ResponseEnvelope::error(
                                    "daemon_stopping",
                                    "daemon closed before replying",
                                ),
                            }
                        }
                    }
                    Err(err) => ResponseEnvelope::error("invalid_request", err.to_string()),
                };

                match encode_line(&response) {
                    Ok(encoded) => {
                        if let Err(err) = write_half.write_all(encoded.as_bytes()).await {
                            debug!(error = %err, "failed to write IPC response");
                            break;
                        }
                        let _ = write_half.flush().await;
                    }
                    Err(err) => {
                        error!(error = %err, "failed to encode IPC response");
                        break;
                    }
                }
            }
            Err(err) => {
                debug!(error = %err, "IPC client read ended");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::windows::named_pipe::ClientOptions;
    use vesper_protocol::Response;

    #[test]
    fn named_pipe_roundtrip_between_server_and_client() {
        let unique_pipe = format!(
            r"\\.\pipe\vesper-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );

        let (cmd_rx, shutdown_tx, handle) =
            start_ipc_server(unique_pipe.clone(), 0, None).expect("start test pipe server");

        // Responder thread simulating daemon main loop
        let responder = std::thread::spawn(move || {
            let cmd = cmd_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("receive IPC command");
            assert_eq!(cmd.request, Request::Shutdown);
            let _ = cmd.reply.send(ResponseEnvelope::ok(Response::Ack {
                message: "bye".into(),
            }));
        });

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let reply = rt.block_on(async {
            let client = ClientOptions::new()
                .open(&unique_pipe)
                .expect("open test pipe");
            let (r, mut w) = tokio::io::split(client);
            let req = encode_line(&RequestEnvelope::new(Request::Shutdown)).unwrap();
            w.write_all(req.as_bytes()).await.unwrap();
            w.flush().await.unwrap();

            let mut reader = BufReader::new(r);
            let mut resp_line = String::new();
            reader.read_line(&mut resp_line).await.unwrap();
            decode_line::<ResponseEnvelope>(&resp_line).unwrap()
        });

        assert_eq!(
            reply,
            ResponseEnvelope::ok(Response::Ack {
                message: "bye".into()
            })
        );

        responder.join().unwrap();
        let _ = shutdown_tx.send(true);
        handle.join().unwrap();
    }
}
