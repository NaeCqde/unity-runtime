//! Typed component lookup on a [`Scene`] node.

use super::{ComponentRef, Scene};
use crate::classes::animator::Animator;
use crate::classes::mono_behaviour::MonoBehaviour;
use crate::classes::renderer::{MeshFilter, Renderer};
use crate::object::{Class, Resolver};
use anyhow::{anyhow, Result};

impl Scene {
    /// The components of `node` whose class id is `class_id`.
    pub fn components_of(&self, node: usize, class_id: i32) -> Vec<&ComponentRef> {
        self.nodes[node]
            .components
            .iter()
            .filter(|c| c.class_id == class_id)
            .collect()
    }

    /// The first component of `node` that reads as `T`.
    pub fn component<T: Class>(&self, resolver: &Resolver<'_>, node: usize) -> Result<Option<T>> {
        match self.nodes[node]
            .components
            .iter()
            .find(|c| T::accepts(c.class_id))
        {
            Some(c) => Ok(Some(read(resolver, c)?)),
            None => Ok(None),
        }
    }

    /// Every component of `node` that reads as `T`.
    pub fn components<T: Class>(&self, resolver: &Resolver<'_>, node: usize) -> Result<Vec<T>> {
        self.nodes[node]
            .components
            .iter()
            .filter(|c| T::accepts(c.class_id))
            .map(|c| read(resolver, c))
            .collect()
    }

    /// The `MeshRenderer` or `SkinnedMeshRenderer` of `node`.
    pub fn renderer(&self, resolver: &Resolver<'_>, node: usize) -> Result<Option<Renderer>> {
        self.component(resolver, node)
    }

    /// The `MeshFilter` of `node`.
    pub fn mesh_filter(&self, resolver: &Resolver<'_>, node: usize) -> Result<Option<MeshFilter>> {
        self.component(resolver, node)
    }

    /// The `Animator` of `node`.
    pub fn animator(&self, resolver: &Resolver<'_>, node: usize) -> Result<Option<Animator>> {
        self.component(resolver, node)
    }

    /// The `MonoBehaviour`s of `node`.
    pub fn mono_behaviours(
        &self,
        resolver: &Resolver<'_>,
        node: usize,
    ) -> Result<Vec<MonoBehaviour>> {
        self.components(resolver, node)
    }
}

fn read<T: Class>(resolver: &Resolver<'_>, c: &ComponentRef) -> Result<T> {
    resolver
        .find(c.file_index, c.path_id)
        .ok_or_else(|| anyhow!("component {} vanished", c.path_id))?
        .typed::<T>()
}
