//! Output schema for the codebase structural index.

use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize, Debug)]
pub struct CodebaseIndex {
    #[serde(rename = "_comment")]
    pub comment: String,
    pub scanned_at: String,
    pub total_files: usize,
    pub modules: BTreeMap<String, ModuleEntry>,
}

#[derive(Serialize, Debug, Default)]
pub struct ModuleEntry {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub imports: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub constants: Vec<ConstantEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<FunctionEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<ClassEntry>,
}

#[derive(Serialize, Debug)]
pub struct FunctionEntry {
    pub name: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decorators: Vec<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub is_async: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<ParamEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct ParamEntry {
    pub name: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub type_annotation: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct ClassEntry {
    pub name: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bases: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decorators: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<FunctionEntry>,
}

#[derive(Serialize, Debug)]
pub struct ConstantEntry {
    pub name: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_preview: Option<String>,
}

fn is_false(v: &bool) -> bool {
    !v
}
