//! Builds the Windows COM bridge (native/windows-com-bridge) that hosts the
//! ADO and OLE DB backends. Nothing is built for other targets.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let bridge = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../native/windows-com-bridge");
    println!("cargo:rerun-if-changed={}", bridge.display());
    println!("cargo:rerun-if-env-changed=DBGW_MSADO_PATH");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        panic!("the ADO and OLE DB backends need the MSVC toolchain (#import of the ADO type library)");
    }

    // The ADO type library ships with Windows (Windows DAC); DBGW_MSADO_PATH
    // overrides the location for unusual build machines.
    let msado = match env::var("DBGW_MSADO_PATH") {
        Ok(p) => PathBuf::from(p),
        Err(_) => {
            let common = env::var("CommonProgramFiles").unwrap_or_else(|_| r"C:\Program Files\Common Files".into());
            PathBuf::from(common).join(r"System\ado\msado15.dll")
        }
    };
    if !msado.is_file() {
        panic!("ADO type library not found at {} (set DBGW_MSADO_PATH)", msado.display());
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let import = format!(
        "#pragma once\n#import \"{}\" rename_namespace(\"ADODB\") rename(\"EOF\", \"adoEOF\")\n",
        msado.display().to_string().replace('\\', "/")
    );
    fs::write(out.join("ado_import.h"), import).expect("write ado_import.h");

    cc::Build::new()
        .cpp(true)
        .files(["common.cpp", "bridge.cpp", "ado.cpp", "oledb.cpp"].iter().map(|f| bridge.join(f)))
        .include(&bridge)
        .include(&out)
        .define("UNICODE", None)
        .define("_UNICODE", None)
        .flag("/std:c++17")
        .flag("/EHsc")
        .flag("/W3")
        .compile("dbgw_com_bridge");
    for lib in ["ole32", "oleaut32", "uuid", "comsuppw"] {
        println!("cargo:rustc-link-lib={}", lib);
    }
}
