use alloc::{format, string::String, vec::Vec};
use iced_x86::{BlockEncoder, BlockEncoderOptions, Decoder, DecoderOptions, InstructionBlock};

pub fn branch(opcode: u8, address: u32, target: u32) -> [u8; 5] {
    let [a, b, c, d] = target.wrapping_sub(address.wrapping_add(5)).to_le_bytes();
    [opcode, a, b, c, d]
}

pub fn append_branch(code: &mut Vec<u8>, base: u32, opcode: u8, target: u32) {
    code.extend(branch(opcode, base.wrapping_add(code.len() as u32), target));
}

pub fn trampoline(original: &[u8], address: u32, destination: u32) -> Result<Vec<u8>, String> {
    let mut instructions = Vec::new();
    let mut decoder = Decoder::with_ip(32, original, u64::from(address), DecoderOptions::NONE);
    while decoder.position() < 5 {
        let instruction = decoder.decode();
        if instruction.is_invalid() {
            return Err(format!(
                "invalid x86 instruction at {:#x}",
                instruction.ip()
            ));
        }
        instructions.push(instruction);
    }
    let continuation = InstructionBlock::new(&instructions, u64::from(destination));
    let relocated = BlockEncoder::encode(32, continuation, BlockEncoderOptions::NONE)
        .map_err(|error| format!("cannot relocate instructions at {address:#x}: {error}"))?;
    let mut code = relocated.code_buffer;
    append_branch(&mut code, destination, 0xe9, decoder.ip() as u32);
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relocates_external_calls_and_jumps_back() {
        let original = branch(0xe8, 0x400000, 0x401234);
        let relocated = trampoline(&original, 0x400000, 0x18000000).unwrap();
        assert_eq!(&relocated[..5], &branch(0xe8, 0x18000000, 0x401234));
        assert_eq!(&relocated[5..], &branch(0xe9, 0x18000005, 0x400005));
    }

    #[test]
    fn keeps_full_instructions_and_retargets_branches_inside_the_block() {
        // Jump to the start of the six-byte MOV in the overwritten region.
        let original = [0x75, 0x01, 0x90, 0x8b, 0x15, 0x11, 0x22, 0x33, 0x44];
        let relocated = trampoline(&original, 0x400000, 0x18000000).unwrap();
        assert_eq!(&relocated[..9], &original);
        assert_eq!(&relocated[9..], &branch(0xe9, 0x18000009, 0x400009));
    }
}
