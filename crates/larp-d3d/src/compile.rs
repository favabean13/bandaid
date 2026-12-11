//! The layer's programs. On the D3D12 host they are compiled from HLSL at run time
//! (`D3DCompile`); here they are compiled to SPIR-V when `larp-spirv` is built, and a program is
//! taken by its module's name, with no compiler in the process.

use crate::com::ID3DBlob;
use crate::own::*;

/// The layer's program `name` (a `larp_spirv` module) as bytecode for a pipeline.
pub fn program(name: &str) -> Result<ID3DBlob> {
    let words = larp_spirv::module(name).ok_or_else(|| invalid(format!("no program {name}")))?;
    // SAFETY: the words' bytes.
    let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 4) };
    Ok(ID3DBlob::new(bytes))
}

/// The layer's program `name` as a `D3D12_SHADER_BYTECODE`, its words alive for the process.
pub fn bytecode(name: &str) -> Result<crate::types::D3D12_SHADER_BYTECODE> {
    let words = larp_spirv::module(name).ok_or_else(|| invalid(format!("no program {name}")))?;
    Ok(crate::types::D3D12_SHADER_BYTECODE {
        pShaderBytecode: words.as_ptr().cast(),
        BytecodeLength: words.len() * 4,
    })
}
