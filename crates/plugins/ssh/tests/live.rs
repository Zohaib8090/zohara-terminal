//! Against a real `sshd`: start one as CLAUDE.md describes (port 2222, key
//! in /tmp/sshd_test), then `cargo test -p ut-plugin-ssh -- --ignored`.

use ut_plugin_ssh::client::{AuthMethod, HostCheck, KnownHosts, SshClient, SshConfig, SshError};

fn server() -> SshConfig {
    let user = std::env::var("USER").unwrap_or_else(|_| "root".into());
    let mut c = SshConfig::new("127.0.0.1", user, AuthMethod::PrivateKeyFile { path: "/tmp/sshd_test/client_key".into(), passphrase: None });
    c.port = 2222;
    c
}

#[test]
#[ignore]
fn a_new_server_is_refused_remembered_and_then_known() {
    let mut known = KnownHosts::default();
    assert!(matches!(SshClient::connect(&server(), Some(&known)), Err(SshError::UnknownHostKey(_))));
    let first = SshClient::connect_checked(&server(), HostCheck::AcceptNew(&known)).unwrap();
    let mut entry = first.host_key("127.0.0.1", 2222).unwrap();
    known.add(entry.clone());
    assert!(SshClient::connect(&server(), Some(&known)).is_ok());
    // A changed key is refused even where new servers are welcome.
    entry.key_base64 = entry.key_base64.replace('A', "B");
    let mut wrong = KnownHosts::default();
    wrong.add(entry);
    assert!(matches!(SshClient::connect_checked(&server(), HostCheck::AcceptNew(&wrong)), Err(SshError::HostKeyChanged(_))));
}

#[test]
#[ignore]
fn commands_run_through_two_jump_hosts() {
    let client = SshClient::connect_through(&[server(), server()], &server(), HostCheck::Off).unwrap();
    assert_eq!(client.exec("echo through").unwrap().stdout, "through\n");
    // More than any buffer on the way holds at once.
    let big = client.exec("head -c 3000000 /dev/zero | tr '\\0' x").unwrap();
    assert_eq!((big.stdout.len(), big.exit_status), (3_000_000, 0));
}
