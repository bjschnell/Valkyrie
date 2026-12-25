//! The keeper and what `valk web` says of it, with a stand-in for the server.

use super::*;
use crate::alone_tests::{Answer, alone, calls, daemon, until};
use valkyrie_proto::Reply;
use valkyrie_proto::client::Client;

/// Stands for `valk web --managed`: runs until it's killed.
const SERVER: &str = "echo $$ > \"$HOME/pid\"; exec /bin/sleep 60";

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn kill(pid: i32) {
    // 0 or less would reach a whole process group.
    assert!(pid > 1, "no pid");
    // SAFETY: a stand-in this test started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

#[test]
fn the_server_follows_the_settings_while_the_daemon_runs() {
    let test = concat!(
        module_path!(),
        "::the_server_follows_the_settings_while_the_daemon_runs"
    );
    let programs = [("server", SERVER), ("tailscale", "exit 1")];
    alone(test, &programs, &[], |dir| {
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let set = |key: &str, value: &str| valkyrie_proto::set_setting(key, value).unwrap();
        let pid = || -> i32 {
            let text = std::fs::read_to_string(dir.join("home/pid")).unwrap_or_default();
            text.trim().parse().unwrap_or(0)
        };
        let servers = || {
            let mut calls = calls(dir);
            calls.retain(|c| c.starts_with("server "));
            calls
        };
        let (one, two) = (free_port(), free_port());
        set(web::LISTEN, &format!("\"127.0.0.1:{one}\""));
        let socket = dir.join("d.sock");
        let tokio = tokio::runtime::Runtime::new().unwrap();
        tokio.spawn(keep(dir.join("bin/server"), socket.clone(), Mode::Settings));

        until("the server", || pid() != 0);
        let first = pid();
        let args = format!(
            "server --socket {} web --managed --listen",
            socket.display()
        );
        assert_eq!(servers(), [format!("{args} 127.0.0.1:{one}")]);
        until("its record", || record_file().exists());

        // Moved: the old one goes before the new one starts.
        set(web::LISTEN, &format!("\"127.0.0.1:{two}\""));
        until("the move", || {
            servers().len() == 2 && ![0, first].contains(&pid())
        });
        assert!(!alive(first));
        assert_eq!(servers()[1], format!("{args} 127.0.0.1:{two}"));

        // Off: gone, with its record, so no later daemon takes it for its own.
        let second = pid();
        set(KEY, "off");
        until("the stop", || !alive(second));
        until("no record", || !record_file().exists());

        // On again; and one that dies is started again.
        set(KEY, "on");
        until("the start", || {
            servers().len() == 3 && ![0, second].contains(&pid())
        });
        let third = pid();
        kill(third);
        until("the next one", || {
            servers().len() == 4 && ![0, third].contains(&pid())
        });
        tokio.shutdown_background();
        kill(pid());
    });
}

#[test]
fn valk_web_says_why_the_server_isnt_there() {
    let test = concat!(module_path!(), "::valk_web_says_why_the_server_isnt_there");
    alone(test, &[], &[], |dir| {
        let runs = [
            (WebRun::Off, "with `valk web server on`"),
            (WebRun::Service, "`valk setup web --remove` takes it away"),
            (
                WebRun::Unmanaged,
                "wasn't started with `valk daemon --web ADDR`",
            ),
        ];
        let tokio = tokio::runtime::Runtime::new().unwrap();
        for (i, (run, why)) in runs.into_iter().enumerate() {
            let socket = dir.join(format!("{i}.sock"));
            daemon(&socket, move |_| {
                Answer::Reply(Reply::WebServerState {
                    state: WebServerState {
                        on: run != WebRun::Off,
                        listen: "127.0.0.1:1".into(),
                        url: None,
                        default_url: String::new(),
                        run,
                        host: HostListenState::default(),
                    },
                })
            });
            let said = tokio.block_on(async {
                let (client, _) = Client::connect(&socket).await.unwrap();
                up(&client).await.unwrap_err().to_string()
            });
            assert!(said.contains(why), "{said}");
        }
    });
}
