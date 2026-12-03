//! WIT handling and componentization of the core module.

use crate::error::{CompileError, Result};
use crate::ir::{Signature, Ty};
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::{Resolve, Type, WorldId, WorldItem};

/// A parsed WIT world plus the exported function signatures we must implement.
pub struct World {
    resolve: Resolve,
    id: WorldId,
    pub exports: Vec<Signature>,
}

impl World {
    pub fn load(wit: &str, world: &str) -> Result<World> {
        let wit_err = |e: anyhow::Error| CompileError::new(format!("WIT error: {e:#}"));
        let mut resolve = Resolve::default();
        let pkg = resolve.push_str("world.wit", wit).map_err(wit_err)?;
        let id = resolve.select_world(&[pkg], Some(world)).map_err(wit_err)?;

        let mut exports = Vec::new();
        for (key, item) in &resolve.worlds[id].exports {
            let name = resolve.name_world_key(key);
            let WorldItem::Function(f) = item else {
                return Err(CompileError::new(format!(
                    "export '{name}': only exported functions are supported"
                )));
            };
            let ty = |t: &Type| {
                primitive(t).ok_or_else(|| {
                    CompileError::new(format!("export '{name}': unsupported type {t:?}"))
                })
            };
            exports.push(Signature {
                name: f.name.clone(),
                params: f
                    .params
                    .iter()
                    .map(|p| Ok((p.name.clone(), ty(&p.ty)?)))
                    .collect::<Result<_>>()?,
                result: f.result.as_ref().map(ty).transpose()?,
            });
        }
        Ok(World {
            resolve,
            id,
            exports,
        })
    }

    /// Embeds the world's metadata into `core` and turns it into a component.
    pub fn encode(&self, mut core: Vec<u8>) -> Result<Vec<u8>> {
        let err = |e: anyhow::Error| CompileError::new(format!("component encoding failed: {e:#}"));
        embed_component_metadata(
            &mut core,
            &self.resolve,
            self.id,
            StringEncoding::UTF8,
            false,
        )
        .map_err(err)?;
        ComponentEncoder::default()
            .module(&core)
            .map_err(err)?
            .validate(true)
            .encode()
            .map_err(err)
    }
}

fn primitive(t: &Type) -> Option<Ty> {
    Some(match t {
        Type::Bool => Ty::Bool,
        Type::S32 => Ty::S32,
        Type::S64 => Ty::S64,
        Type::U32 => Ty::U32,
        Type::U64 => Ty::U64,
        Type::F32 => Ty::F32,
        Type::F64 => Ty::F64,
        _ => return None,
    })
}
