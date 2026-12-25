//! Rest pose of skinned primitives, with the checks of the animation importer.
#[cfg(feature = "animation")]
pub(super) use enabled::Skins;
#[cfg(not(feature = "animation"))]
pub(super) use disabled::Skins;

#[cfg(feature = "animation")]
mod enabled {
    use super::super::super::{Document, PrimitiveDef};
    use crate::animation::Skin;
    use crate::animation_import::{influences, read_skins, validate_skin_attributes};
    use crate::{invalid, Error};

    pub(in super::super) struct Skins(Vec<Skin>);

    impl Skins {
        pub(in super::super) fn read(doc: &Document, buffers: &[Vec<u8>], active: &[bool]) -> Result<Self, Error> {
            let mut parents = vec![None; doc.nodes.len()];
            for (i, node) in doc.nodes.iter().enumerate() {
                for &child in &node.children {
                    parents[child] = Some(i);
                }
            }
            read_skins(doc, buffers, &parents, active).map(Self)
        }

        pub(in super::super) fn deform(
            &mut self,
            doc: &Document,
            buffers: &[Vec<u8>],
            primitive: &PrimitiveDef,
            skin: usize,
            global: &[[[f32; 4]; 4]],
            positions: &mut [[f32; 3]],
        ) -> Result<(), Error> {
            let skin = self.0.get(skin).ok_or_else(|| invalid("node skin index out of range"))?;
            validate_skin_attributes(doc, primitive, positions.len())?;
            let palette: Vec<_> = skin
                .joints
                .iter()
                .zip(&skin.inverse_bind_matrices)
                .map(|(&joint, &inverse)| super::super::multiply(global[joint as usize], inverse))
                .collect();
            for (i, position) in positions.iter_mut().enumerate() {
                let (joints, weights) = influences(doc, buffers, primitive, i, palette.len())?;
                let source = *position;
                *position = std::array::from_fn(|r| {
                    (0..4)
                        .map(|n| {
                            let m = &palette[joints[n] as usize];
                            weights[n] * (m[0][r] * source[0] + m[1][r] * source[1] + m[2][r] * source[2] + m[3][r])
                        })
                        .sum()
                });
            }
            Ok(())
        }
    }
}

#[cfg(not(feature = "animation"))]
mod disabled {
    use super::super::super::{Document, PrimitiveDef};
    use crate::{invalid, Error};

    pub(in super::super) struct Skins;

    impl Skins {
        pub(in super::super) fn read(doc: &Document, _: &[Vec<u8>], _: &[bool]) -> Result<Self, Error> {
            if doc.skins.is_some() || doc.nodes.iter().any(|node| node.skin.is_some()) {
                return Err(invalid("skinned models need the `animation` feature"));
            }
            Ok(Self)
        }

        pub(in super::super) fn deform(
            &mut self,
            _: &Document,
            _: &[Vec<u8>],
            _: &PrimitiveDef,
            _: usize,
            _: &[[[f32; 4]; 4]],
            _: &mut [[f32; 3]],
        ) -> Result<(), Error> {
            Err(invalid("skinned models need the `animation` feature"))
        }
    }
}
