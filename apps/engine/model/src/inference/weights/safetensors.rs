

//.so basically old pytorch checkpoints used python pickle, which runs arbitrary code on load, so i have to deserialize the whole file
// before touching one tensor
// safetensors replaces that with a flat binary layout of the flat binary layout of three pieces glued together back to back on disk
// [8byte little endian ] [nbyte utf 8 json header] [raw float bytes at 8+N]


use std::collections::BtreeMap; // sorted map so tensor iteration order stays deterministic
use std::fs::File;
use std::io::Read; //trait must be in scope to call file.read_exact
use std::path::{Path, PathBuf}; // borrowed vs owned path, same split as &str vs String


use piramid_core::error::InferenceError; 
use serde::Deserialize;

use crate::inference::architecture::Precision;

// maximum header len accepted from a safetensors file 
const MAX_HEADER_BYTES: u64 = 100 * 1024 * 1024;

// metadata for one tensor stored inside a safetensors file 

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TensorDescriptor {
    // floating- point precision of the tensor elements
    pub dtype: Precision,
    // dimensions of the tensor from outermost to inner most
    pub shape: Vec<usize>,

    // byte offset from the start of the file data section 
    pub offset: u64,

    // payload size in bytes
    pub byte_len: u64,


}

// stores PathBuf instead of an open file so sharded models do not hold dozens of FDs open
// and beacuse FIle::seek needs &mut File whereas Pathbuf keeps this struct
// %self and Clone, parsed ehader and tensor index of a single safetensors file

#[derive(Debug, Clone)]
pub struct SafetensorsFile {
    path: PathBuf,
    data_start: u64,
    tensors: BTreeMap<String, TensorDescriptor>,
}

// private. wire struct so untrusted json gets validated before becoming a tensorDescriptor