#![allow(dead_code)]

const LIMIT_SECS: u32 = 120;

fn bounded(command: &str) -> String {
    format!("/usr/bin/perl -e 'alarm {LIMIT_SECS}; exec @ARGV' {command}")
}

pub fn hold(fifo: &str) -> String {
    bounded(&format!("/usr/bin/head -n 1 \"{fifo}\""))
}

pub fn read_line(fifo: &str) -> String {
    bounded(&format!("/bin/sh -c 'read line < \"$0\"' \"{fifo}\""))
}

pub fn wait_for(file: &str) -> String {
    bounded(&format!(
        "/bin/sh -c 'while [ ! -f \"$0\" ]; do /bin/sleep 0.05; done' {file}"
    ))
}
