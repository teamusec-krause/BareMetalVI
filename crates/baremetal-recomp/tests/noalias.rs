//! `BAREMETAL_LIFT_NOALIAS` (#983): what clang makes of a unit with a noalias `Cpu`, and that the ordered accesses
//! still order the accesses around them.
#![cfg(target_os = "macos")]

#[macro_use]
mod common;

use common::*;
use iced_x86::code_asm::*;
use std::path::Path;
use std::process::Command;

const CAPTURE: [&str; 2] = ["-mllvm", "-capture-tracking-max-uses-to-explore=100000"];

fn asm(dir: &Path, file: &str, flags: &[&str]) -> String {
    run(Command::new("clang")
        .args(["-arch", "arm64", "-O2", "-ffp-contract=off", "-w", "-DRT_TSO", "-S", "-o", "-", "-I"])
        .arg(dir)
        .args(flags)
        .arg(dir.join(file)))
}

/// The instructions of function `name`, one per line.
fn body<'a>(asm: &'a str, name: &str) -> Vec<&'a str> {
    let label = format!("_{name}:");
    asm.lines()
        .skip_while(|l| !l.starts_with(&label))
        .skip(1)
        .take_while(|l| !l.contains(".cfi_endproc"))
        .map(str::trim)
        .filter(|l| l.starts_with(|c: char| c.is_ascii_lowercase()))
        .collect()
}

fn count(b: &[&str], pre: &[&str]) -> usize {
    b.iter().filter(|l| pre.iter().any(|p| l.starts_with(p))).count()
}

/// A leaf that loads and stores guest memory writes back only the registers it changed.
#[test]
fn a_leaf_keeps_unchanged_registers_out_of_the_cpu() {
    if !have_tools() {
        eprintln!("skipped: needs clang");
        return;
    }
    let cases = vec![case("noalias", "leaf", Kind::Int, |a, _| {
        a.mov(rax, qword_ptr(rcx + 8))?;
        a.add(rax, rdx)?;
        a.mov(dword_ptr(rcx + 32), eax)?;
        a.ret()
    })];
    let (dir, spans) = prepare("noalias_leaf", &cases, 0);
    write_runtime(&dir);
    let unit = std::fs::read_to_string(dir.join("unit.c")).unwrap();
    std::fs::write(dir.join("noalias.c"), baremetal_recomp::noalias::rewrite(&unit)).unwrap();
    let f = format!("f_{:x}", spans[0].0);
    let (base, na) = (asm(&dir, "unit.c", &[]), asm(&dir, "noalias.c", &["-DRT_NOALIAS", CAPTURE[0], CAPTURE[1]]));
    let (b, n) = (body(&base, &f), body(&na, &f));
    let (mb, mn) = (count(&b, &["ld", "st"]), count(&n, &["ld", "st"]));
    eprintln!("loads and stores: default {mb}, noalias {mn}");
    assert!(mn > 0 && mn * 3 < mb, "default {mb}, noalias {mn}:\n{}", n.join("\n"));
    assert!(count(&n, &["ldapr"]) >= 1 && count(&n, &["stlr"]) >= 1, "lost an ordered access:\n{}", n.join("\n"));
}

/// The guest stack is plain memory that can be shared: a store before an ordered store must stay before it, and a load
/// after an ordered load must stay after it. Without a compiler barrier clang merges each pair below.
#[test]
fn ordered_accesses_keep_plain_accesses_on_their_side() {
    if !have_tools() {
        eprintln!("skipped: needs clang");
        return;
    }
    let dir = workdir("noalias_order");
    write_runtime(&dir);
    let mut src = String::from("#define IMAGE_BASE 0\n#include \"rt.h\"\n");
    for (n, t) in [("8", "u8"), ("16", "u16"), ("32", "u32"), ("64", "u64")] {
        src.push_str(&format!(
            "void st_{n}(u8 *stack, u8 *flag) {{ st64(stack, 1); o_st{n}(flag, 7); st64(stack, 2); }}\n\
             u64 ld_{n}(u8 *stack, u8 *flag) {{ u64 a = ld64(stack); {t} f = o_ld{n}(flag); return a * 3 + f + ld64(stack); }}\n"
        ));
    }
    std::fs::write(dir.join("order.c"), src).unwrap();
    let out = asm(&dir, "order.c", &["-DRT_NOALIAS"]);
    for n in ["8", "16", "32", "64"] {
        let s = body(&out, &format!("st_{n}"));
        let at = s.iter().position(|l| l.starts_with("stlr")).unwrap_or_else(|| panic!("no stlr in st_{n}: {s:?}"));
        assert!(count(&s[..at], &["str", "stur"]) >= 1 && count(&s[at..], &["str", "stur"]) >= 1, "st_{n}: {s:?}");
        let l = body(&out, &format!("ld_{n}"));
        let at = l.iter().position(|l| l.starts_with("ldap")).unwrap_or_else(|| panic!("no ldapr in ld_{n}: {l:?}"));
        assert!(count(&l[..at], &["ldr", "ldur"]) >= 1 && count(&l[at + 1..], &["ldr", "ldur"]) >= 1, "ld_{n}: {l:?}");
    }
}
