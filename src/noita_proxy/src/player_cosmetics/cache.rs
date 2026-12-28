//! Render the local palette once per appearance, and write peer-specific
//! references separately. Never let a PNG error unwind the network thread.
use super::{
    PlayerPngDesc, create_arm,
    files::{Batch, PARTS},
    get_player_skin, optional_cosmetic_sprite, replace_color, replace_color_opt, rgb_to_hex, to_u8,
};
use crate::net::omni::OmniPeerId;
use image::{
    ImageEncoder, ImageFormat, ImageReader, Limits, Rgba, RgbaImage, codecs::png::PngEncoder,
};
use rustc_hash::FxHashMap;
use std::{fs, io, path::Path};

const PLAYER: &str = "files/system/player";
const PREFIX: &str = "mods/quant.ew/files/system/player/tmp/";

fn invalid(why: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn png(img: &RgbaImage) -> io::Result<Vec<u8>> {
    let mut buf = vec![];
    PngEncoder::new(&mut buf)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(invalid)?;
    Ok(buf)
}

fn load(path: &Path) -> io::Result<RgbaImage> {
    let mut reader = ImageReader::open(path)?;
    reader.set_format(ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader
        .decode()
        .map_err(|e| invalid(format!("{}: {e}", path.display())))?
        .into_rgba8())
}

fn insert(xml: &str, n: usize, lines: &[String]) -> io::Result<String> {
    let mut parts: Vec<&str> = xml.lines().collect();
    if parts.len() < n {
        return Err(invalid("Incomplete player XML"));
    }
    for line in lines {
        parts.insert(n, line);
    }
    Ok(parts.join("\n") + "\n")
}

fn replaced(mut s: String, pairs: &[(&str, String)]) -> io::Result<String> {
    for (marker, value) in pairs {
        if !s.contains(marker) {
            return Err(invalid(format!("Missing sprite marker {marker}")));
        }
        s = s.replace(marker, value);
    }
    Ok(s)
}

struct Palette {
    desc: PlayerPngDesc,
    icon: RgbaImage,
    images: Vec<(String, Vec<u8>)>,
    arrows: [Vec<u8>; 2],
    uv: Vec<u8>,
    base: String,
    main: String,
    arm: String,
    lukki: String,
    cape: String,
}

impl Palette {
    fn render(root: &Path, desc: PlayerPngDesc) -> io::Result<Self> {
        let dir = root.join(PLAYER);
        let rgb = desc.colors;
        let main = Rgba::from(to_u8(rgb.player_main));
        let alt = Rgba::from(to_u8(rgb.player_alt));
        let arm = Rgba::from(to_u8(rgb.player_arm));
        let mut images = Vec::with_capacity(19);
        let mut sheet = load(&dir.join("unmodified.png"))?;
        if sheet.width() < 8 || sheet.height() < 17 {
            return Err(invalid("Truncated player spritesheet"));
        }
        let icon = get_player_skin(
            image::imageops::crop_imm(&sheet, 1, 1, 7, 16).to_image(),
            desc,
        );
        images.push(("_icon.png".into(), png(&icon)?));
        replace_color(&mut sheet, main, alt, arm);
        images.push((".png".into(), png(&sheet)?));
        for pixel in sheet.pixels_mut() {
            pixel.0[3] = pixel.0[3].min(64);
        }
        images.push(("_dc.png".into(), png(&sheet)?));
        drop(sheet);
        let recolor = |p: &Path| -> io::Result<Vec<u8>> {
            let mut img = load(p)?;
            replace_color(&mut img, main, alt, arm);
            png(&img)
        };
        let outline = |name: &str| -> io::Result<Vec<u8>> {
            let mut img = load(&root.join(name))?;
            replace_color_opt(&mut img, main, alt, arm, desc.invert_border);
            png(&img)
        };
        images.push((
            "_lukki.png".into(),
            recolor(&dir.join("unmodified_lukki.png"))?,
        ));
        for name in ["knee.png", "limb_a.png", "limb_b.png"] {
            images.push((format!("_{name}"), recolor(&dir.join(name))?));
        }
        for part in PARTS {
            images.push((format!("_ragdoll_{part}"), recolor(&dir.join(part))?));
        }
        images.push((
            "_map.png".into(),
            recolor(&root.join("files/system/map/icon.png"))?,
        ));
        images.push((
            "_ping.png".into(),
            outline("files/system/player_ping/arrow.png")?,
        ));
        images.push((
            "_cursor.png".into(),
            outline("files/resource/sprites/cursor.png")?,
        ));
        images.push((
            "_arm.png".into(),
            png(&create_arm(Rgba::from(to_u8(rgb.player_forearm))))?,
        ));
        let arrows = [
            outline("files/system/player_arrows/arrow.png")?,
            outline("files/system/player_arrows/arrow_host.png")?,
        ];
        let raw = |name: &str| fs::read_to_string(dir.join(format!("unmodified{name}.xml")));
        let cape = insert(
            &raw("_cape")?,
            16,
            &[
                format!("cloth_color=\"0xFF{}\"", rgb_to_hex(to_u8(rgb.player_cape))),
                format!(
                    "cloth_color_edge=\"0xFF{}\"",
                    rgb_to_hex(to_u8(rgb.player_cape_edge))
                ),
            ],
        )?;
        Ok(Self {
            desc,
            icon,
            images,
            arrows,
            uv: fs::read(dir.join("player_uv.png"))?,
            base: raw("_base")?,
            main: raw("")?,
            arm: raw("_arm")?,
            lukki: raw("_lukki")?,
            cape,
        })
    }

    fn install(&self, root: &Path, id: &str, is_host: bool) -> io::Result<()> {
        let mut batch = Batch::new(root, id)?;
        for (suffix, data) in &self.images {
            batch.write(suffix, data)?;
        }
        batch.write("_arrow.png", &self.arrows[usize::from(is_host)])?;
        let mut ragdoll = String::new();
        for part in PARTS.into_iter().rev() {
            ragdoll += &format!("{PREFIX}{id}_ragdoll_{part}\n");
        }
        batch.write("_ragdoll.txt", ragdoll)?;
        batch.write("_cape.xml", &self.cape)?;
        for (kind, xml) in [("", &self.main), ("_dc", &self.main), ("_arm", &self.arm)] {
            let filename = format!("filename=\"{PREFIX}{id}{kind}.png\"");
            batch.write(&format!("{kind}.xml"), insert(xml, 1, &[filename])?)?;
        }
        batch.write(
            "_lukki.xml",
            replaced(
                self.lukki.clone(),
                &[("MARKER_LUKKI_PNG", format!("{PREFIX}{id}_lukki.png"))],
            )?,
        )?;
        batch.uv(&self.uv)?;
        let c = self.desc.cosmetics;
        batch.write(
            "_base.xml",
            replaced(
                self.base.clone(),
                &[
                    (
                        "MARKER_HAT2_ENABLED",
                        optional_cosmetic_sprite(c[0], "data/enemies_gfx/player_hat2.xml"),
                    ),
                    (
                        "MARKER_AMULET_ENABLED",
                        optional_cosmetic_sprite(c[1], "data/enemies_gfx/player_amulet.xml"),
                    ),
                    (
                        "MARKER_AMULET_GEM_ENABLED",
                        optional_cosmetic_sprite(c[2], "data/enemies_gfx/player_amulet_gem.xml"),
                    ),
                    ("MARKER_MAIN_SPRITE", format!("{PREFIX}{id}.xml")),
                    ("MARKER_LUKKI_SPRITE", format!("{PREFIX}{id}_lukki.xml")),
                    ("MARKER_ARM_SPRITE", format!("{PREFIX}{id}_arm.xml")),
                    ("MARKER_CAPE", format!("{PREFIX}{id}_cape.xml")),
                    ("RAGDOLL_MARKER", format!("{PREFIX}{id}_ragdoll.txt")),
                ],
            )?,
        )?;
        batch.publish()
    }
}

#[derive(Default)]
pub(crate) struct SpriteCache {
    // Bounded single-entry raster cache. New joins commonly reuse the default palette.
    palette: Option<Palette>,
    active: FxHashMap<OmniPeerId, (PlayerPngDesc, bool)>,
}
impl SpriteCache {
    pub(crate) fn apply(
        &mut self,
        root: &Path,
        peer: OmniPeerId,
        desc: PlayerPngDesc,
        host: bool,
    ) -> io::Result<Option<RgbaImage>> {
        if self.active.get(&peer) == Some(&(desc, host)) {
            return Ok(None);
        }
        // Never allow a partial publication to be counted as a cache hit on retry.
        self.active.remove(&peer);
        if self.palette.as_ref().is_none_or(|p| p.desc != desc) {
            self.palette = Some(Palette::render(root, desc)?);
        }
        let p = self
            .palette
            .as_ref()
            .ok_or_else(|| invalid("Player palette unavailable"))?;
        p.install(root, &peer.as_hex(), host)?;
        self.active.insert(peer, (desc, host));
        Ok(Some(p.icon.clone()))
    }
    pub(crate) fn forget(&mut self, peer: OmniPeerId) {
        self.active.remove(&peer);
    }
    pub(crate) fn keep_local(&mut self, local: OmniPeerId) {
        self.active.retain(|p, _| *p == local);
    }
}
