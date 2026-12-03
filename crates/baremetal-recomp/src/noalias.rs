//! `BAREMETAL_LIFT_NOALIAS` (#983): tells clang that the `Cpu` of a lifted function is not guest memory.
//!
//! clang must assume that a guest store or an ordered access may change the `Cpu`, so every function loads and stores
//! registers it never changes. Guest code has no pointer to a `Cpu` (it lives in `rt_call_guest`'s frame), so the pass
//! marks the parameter of each lifted function `restrict`. The macros are in rt.h, under `-DRT_NOALIAS`:
//! - `RT_CPU_NA` (definitions): `restrict` and `noescape`.
//! - `RT_CPU_IN` (declarations): `noescape`, or the first call would make the `Cpu` reachable from everywhere. It holds:
//!   librt keeps the pointer only while the call runs (`rt_cur`, `RtFrame`).
//! - `RT_NOALIAS_FN`: `noinline`. A fault is attributed to the guest function by its host address, as in `write_spill`.
//!
//! Functions with landing pads keep the plain pointer: a fault in them reads `c->rip` and the registers from the `Cpu`,
//! and only a compiler barrier puts those stores before the access that may fault. In the other functions a fault
//! handler sees the `Cpu` as of some earlier spill, as before.

/// Rewrites a lifted C unit: the prototypes of lifted functions, and the definitions whose body is the function itself
/// (it starts with the prologue). Wrappers, `fb_` bodies, pads and trap stubs stay as they are.
pub fn rewrite(unit: &str) -> String {
    let mut out = String::with_capacity(unit.len() + unit.len() / 32);
    for line in unit.split_inclusive('\n') {
        match head(line) {
            Some((name, rest)) if rest.trim_end() == ";" => out.push_str(&format!("void {name}(RT_CPU_IN c){rest}")),
            Some((name, rest)) if rest.starts_with(" { FUNC_PROLOGUE") => {
                out.push_str(&format!("RT_NOALIAS_FN void {name}(RT_CPU_NA c){rest}"))
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// The name and the text after the parameter list of a line that declares or defines a lifted function `f_<rva>`.
fn head(line: &str) -> Option<(&str, &str)> {
    let l = line.strip_prefix("__attribute__((noinline)) ").unwrap_or(line).strip_prefix("void ")?;
    let (name, rest) = l.split_once("(Cpu *c)")?;
    let rva = name.strip_prefix("f_")?;
    (!rva.is_empty() && rva.bytes().all(|b| b.is_ascii_hexdigit())).then_some((name, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_get_noalias_and_declarations_noescape() {
        let u = "#include \"rt.h\"\nvoid f_2(Cpu *c);\nvoid f_1(Cpu *c) { FUNC_PROLOGUE();\nr0 = 1; SPILL(); f_2(c); RELOAD(); return; }\n";
        assert_eq!(
            rewrite(u),
            "#include \"rt.h\"\nvoid f_2(RT_CPU_IN c);\nRT_NOALIAS_FN void f_1(RT_CPU_NA c) { FUNC_PROLOGUE();\nr0 = 1; SPILL(); f_2(c); RELOAD(); return; }\n"
        );
    }

    /// The narrowed functions of BAREMETAL_LIFT_WRITE_SPILL start with their own attribute.
    #[test]
    fn narrowed_functions_are_rewritten_too() {
        let u = "__attribute__((noinline)) void f_1(Cpu *c) { FUNC_PROLOGUE_Y();\nreturn; }\n";
        assert!(rewrite(u).contains("void f_1(RT_CPU_NA c) { FUNC_PROLOGUE_Y();"), "{}", rewrite(u));
    }

    /// A fault in a function with landing pads reads `c->rip` and the registers from the `Cpu`, and only a compiler
    /// barrier orders those stores. A noalias `Cpu` is outside that barrier, so these functions keep the plain pointer.
    #[test]
    fn functions_with_landing_pads_stubs_and_pads_keep_the_plain_pointer() {
        let u = "static void fb_1(Cpu *c, int resume) { FUNC_PROLOGUE();\nreturn; }\n\
                 void f_1(Cpu *c) { RtFrame fr; rt_frame_enter(&fr, c); fb_1(c, 0); rt_frame_leave(&fr); }\n\
                 void pad_1_5(Cpu *c) { rt_resume(c->r, c->x, (u64)H(0x5ull), 0); }\n\
                 void f_3(Cpu *c) { (void)c; rt_trap(\"unlifted function 0x3: x\"); }\n";
        assert_eq!(rewrite(u), u);
    }
}
