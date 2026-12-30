use crate::sound_pack::collect_valid_sound_pack_sounds;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Cursor,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::UNIX_EPOCH,
};

pub const DEFAULT_FRAME_WIDTH: u32 = 192;
pub const DEFAULT_FRAME_HEIGHT: u32 = 208;
pub const DEFAULT_GRID_COLUMNS: u32 = 8;
pub const DEFAULT_GRID_ROWS: u32 = 9;
const SPRITE_V2_GRID_ROWS: u32 = 11;
pub const MAX_PET_SOUND_BYTES: u64 = 16 * 1024 * 1024;
pub const SYSTEM_PET_PREFIX: &str = "system:";
pub const USER_PET_PREFIX: &str = "user:";
static PREVIEW_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PetNamespace {
    System,
    User,
}

impl PetNamespace {
    pub fn prefix(self) -> &'static str {
        match self {
            PetNamespace::System => SYSTEM_PET_PREFIX,
            PetNamespace::User => USER_PET_PREFIX,
        }
    }
}

pub fn runtime_pet_id(namespace: PetNamespace, storage_id: &str) -> String {
    format!("{}{}", namespace.prefix(), storage_id)
}

pub fn system_pet_id(storage_id: &str) -> String {
    runtime_pet_id(PetNamespace::System, storage_id)
}

pub fn user_pet_id(storage_id: &str) -> String {
    runtime_pet_id(PetNamespace::User, storage_id)
}

pub fn parse_runtime_pet_id(runtime_id: &str) -> Option<(PetNamespace, &str)> {
    if let Some(raw) = runtime_id.strip_prefix(SYSTEM_PET_PREFIX) {
        return Some((PetNamespace::System, raw));
    }
    if let Some(raw) = runtime_id.strip_prefix(USER_PET_PREFIX) {
        return Some((PetNamespace::User, raw));
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PetManifest {
    pub id: String,
    #[serde(default)]
    pub slug: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_frame_width")]
    pub frame_width: u32,
    #[serde(default = "default_frame_height")]
    pub frame_height: u32,
    #[serde(default = "default_grid_columns")]
    pub grid_columns: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_rows: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite_version_number: Option<u32>,
    #[serde(default)]
    pub built_in: bool,
    #[serde(default)]
    pub copet: Option<CoPetMetadata>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl PetManifest {
    fn sprite_pixel_ratio(&self) -> Option<u32> {
        let ratio = self.copet.as_ref()?.sprite_pixel_ratio?;
        (ratio > 1 && self.frame_width % ratio == 0 && self.frame_height % ratio == 0)
            .then_some(ratio)
    }

    fn resolved_grid_rows(&self) -> u32 {
        self.grid_rows.unwrap_or_else(|| {
            if self.sprite_version_number == Some(2) {
                SPRITE_V2_GRID_ROWS
            } else {
                DEFAULT_GRID_ROWS
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoPetMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite_pixel_ratio: Option<u32>,
    #[serde(default)]
    pub sound: Option<PetSounds>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PetSounds {
    #[serde(default)]
    pub interaction_sounds: PetInteractionSounds,
    #[serde(default)]
    pub agent_sounds: PetAgentSounds,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PetInteractionSounds {
    #[serde(default)]
    pub click: Option<String>,
    #[serde(default)]
    pub double_click: Option<String>,
    #[serde(default)]
    pub petted: Option<String>,
    #[serde(default)]
    pub petted_slow: Option<String>,
    #[serde(default)]
    pub drag_land: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PetAgentSounds {
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub editing: Option<String>,
    #[serde(default)]
    pub inspecting: Option<String>,
    #[serde(default)]
    pub awaiting_approval: Option<String>,
    #[serde(default)]
    pub celebrating: Option<String>,
    #[serde(default)]
    pub failed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PetSummary {
    pub id: String,
    pub slug: String,
    pub display_name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite_pixel_ratio: Option<u32>,
    pub frame_width: u32,
    pub frame_height: u32,
    pub grid_columns: u32,
    pub grid_rows: u32,
    pub built_in: bool,
    pub sprite_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sounds: Option<PetSounds>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetPackage {
    pub manifest: PetManifest,
    pub sprite_path: PathBuf,
    pub preview_path: Option<PathBuf>,
    pub sounds: Option<PetSounds>,
}

impl PetPackage {
    pub fn summary(self, namespace: PetNamespace, storage_id: &str) -> PetSummary {
        let grid_rows = self.manifest.resolved_grid_rows();
        // The manifest uses texture pixels. Window layout and animation offsets use CSS pixels.
        let sprite_pixel_ratio = self.manifest.sprite_pixel_ratio();
        let ratio = sprite_pixel_ratio.unwrap_or(1);
        let slug = if self.manifest.slug.is_empty() {
            storage_id.to_string()
        } else {
            self.manifest.slug
        };

        PetSummary {
            id: runtime_pet_id(namespace, storage_id),
            slug,
            display_name: self.manifest.display_name,
            description: self.manifest.description,
            sprite_pixel_ratio,
            frame_width: self.manifest.frame_width / ratio,
            frame_height: self.manifest.frame_height / ratio,
            grid_columns: self.manifest.grid_columns,
            grid_rows,
            built_in: matches!(namespace, PetNamespace::System),
            sprite_path: self.sprite_path.to_string_lossy().into_owned(),
            preview_path: self
                .preview_path
                .map(|path| path.to_string_lossy().into_owned()),
            sounds: self.sounds,
        }
    }

    pub fn sound_file_paths(&self) -> Vec<PathBuf> {
        let Some(sounds) = self.sounds.as_ref() else {
            return Vec::new();
        };

        [
            sounds.interaction_sounds.click.as_ref(),
            sounds.interaction_sounds.double_click.as_ref(),
            sounds.interaction_sounds.petted.as_ref(),
            sounds.interaction_sounds.petted_slow.as_ref(),
            sounds.interaction_sounds.drag_land.as_ref(),
            sounds.agent_sounds.thinking.as_ref(),
            sounds.agent_sounds.editing.as_ref(),
            sounds.agent_sounds.inspecting.as_ref(),
            sounds.agent_sounds.awaiting_approval.as_ref(),
            sounds.agent_sounds.celebrating.as_ref(),
            sounds.agent_sounds.failed.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .collect()
    }
}

pub fn find_sprite_path(dir: &Path) -> Option<PathBuf> {
    let webp = dir.join("spritesheet.webp");
    if webp.is_file() {
        return Some(webp);
    }

    let png = dir.join("spritesheet.png");
    if png.is_file() {
        return Some(png);
    }

    None
}

pub fn find_preview_path(dir: &Path) -> Option<PathBuf> {
    let webp = dir.join("preview.webp");
    if webp.is_file() {
        return Some(webp);
    }

    let png = dir.join("preview.png");
    if png.is_file() {
        return Some(png);
    }

    None
}

pub fn ensure_cached_preview(package: &PetPackage, cache_dir: &Path) -> Option<PathBuf> {
    if let Some(existing) = package.preview_path.as_ref().filter(|path| path.is_file()) {
        return Some(existing.clone());
    }

    let metadata = fs::metadata(&package.sprite_path).ok()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return None;
    }

    let modified_nanos = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let ratio = package.manifest.sprite_pixel_ratio().unwrap_or(1);

    let mut hasher = Sha256::new();
    hasher.update(package.sprite_path.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hasher.update(metadata.len().to_le_bytes());
    hasher.update(modified_nanos.to_le_bytes());
    hasher.update(package.manifest.frame_width.to_le_bytes());
    hasher.update(package.manifest.frame_height.to_le_bytes());
    hasher.update(ratio.to_le_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();

    let cache_path = cache_dir.join(format!("{hex}.webp"));
    if cache_path.is_file() {
        return Some(cache_path);
    }

    let decoded = image::open(&package.sprite_path).ok()?;
    let crop_w = package.manifest.frame_width.min(decoded.width()).max(1);
    let crop_h = package.manifest.frame_height.min(decoded.height()).max(1);
    let cropped = decoded.crop_imm(0, 0, crop_w, crop_h);
    let logical_w = (crop_w / ratio).max(1);
    let logical_h = (crop_h / ratio).max(1);
    let preview_image = if logical_w < crop_w
        || logical_h < crop_h
        || logical_w > DEFAULT_FRAME_WIDTH
        || logical_h > DEFAULT_FRAME_HEIGHT
    {
        cropped.resize(
            logical_w.min(DEFAULT_FRAME_WIDTH),
            logical_h.min(DEFAULT_FRAME_HEIGHT),
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        cropped
    };

    let mut encoded = Cursor::new(Vec::new());
    preview_image
        .write_to(&mut encoded, image::ImageFormat::WebP)
        .ok()?;
    let bytes = encoded.into_inner();
    if bytes.is_empty() {
        return None;
    }

    fs::create_dir_all(cache_dir).ok()?;
    let seq = PREVIEW_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = cache_dir.join(format!("{hex}.tmp.{}.{seq}.webp", std::process::id()));
    if fs::write(&tmp_path, bytes).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return None;
    }
    if fs::rename(&tmp_path, &cache_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return cache_path.is_file().then_some(cache_path);
    }

    Some(cache_path)
}

pub fn collect_pet_sounds(manifest: &PetManifest, package_dir: &Path) -> Option<PetSounds> {
    collect_embedded_pet_sounds(manifest, package_dir)
        .or_else(|| collect_sound_pack_sounds(manifest, package_dir))
}

fn collect_embedded_pet_sounds(manifest: &PetManifest, package_dir: &Path) -> Option<PetSounds> {
    let raw_sounds = manifest.copet.as_ref()?.sound.as_ref()?;
    let sounds = PetSounds {
        interaction_sounds: PetInteractionSounds {
            click: valid_sound_path(raw_sounds.interaction_sounds.click.as_deref(), package_dir),
            double_click: valid_sound_path(
                raw_sounds.interaction_sounds.double_click.as_deref(),
                package_dir,
            ),
            petted: valid_sound_path(raw_sounds.interaction_sounds.petted.as_deref(), package_dir),
            petted_slow: valid_sound_path(
                raw_sounds.interaction_sounds.petted_slow.as_deref(),
                package_dir,
            ),
            drag_land: valid_sound_path(
                raw_sounds.interaction_sounds.drag_land.as_deref(),
                package_dir,
            ),
        },
        agent_sounds: PetAgentSounds {
            thinking: valid_sound_path(raw_sounds.agent_sounds.thinking.as_deref(), package_dir),
            editing: valid_sound_path(raw_sounds.agent_sounds.editing.as_deref(), package_dir),
            inspecting: valid_sound_path(
                raw_sounds.agent_sounds.inspecting.as_deref(),
                package_dir,
            ),
            awaiting_approval: valid_sound_path(
                raw_sounds.agent_sounds.awaiting_approval.as_deref(),
                package_dir,
            ),
            celebrating: valid_sound_path(
                raw_sounds.agent_sounds.celebrating.as_deref(),
                package_dir,
            ),
            failed: valid_sound_path(raw_sounds.agent_sounds.failed.as_deref(), package_dir),
        },
    };

    if has_any_sound(&sounds) {
        Some(sounds)
    } else {
        None
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SoundPackManifest {
    id: String,
    #[serde(flatten)]
    sounds: PetSounds,
}

fn collect_sound_pack_sounds(manifest: &PetManifest, package_dir: &Path) -> Option<PetSounds> {
    let pack_dir = sound_pack_dir(manifest, package_dir)?;
    let sound_json = pack_dir.join("sound.json");
    if !sound_json.is_file() {
        return None;
    }
    let pack: SoundPackManifest = serde_json::from_slice(&fs::read(sound_json).ok()?).ok()?;
    if pack.id != manifest.id {
        return None;
    }

    collect_valid_sound_pack_sounds(&pack.sounds, &pack_dir)
}

fn sound_pack_dir(manifest: &PetManifest, package_dir: &Path) -> Option<PathBuf> {
    let pets_dir = package_dir.parent()?;
    let root = pets_dir.parent()?;
    Some(root.join("sounds").join(&manifest.id))
}

fn valid_sound_path(raw: Option<&str>, package_dir: &Path) -> Option<String> {
    let raw = raw?;
    if raw.contains('\\') {
        return None;
    }

    let relative_path = Path::new(raw);
    if relative_path.is_absolute()
        || relative_path
            .extension()
            .and_then(|extension| extension.to_str())
            != Some("mp3")
        || !relative_path.starts_with(Path::new("copet/sound"))
        || relative_path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_)
                    | Component::RootDir
                    | Component::ParentDir
                    | Component::CurDir
            )
        })
    {
        return None;
    }

    let package_root = canonical_package_root(package_dir)?;
    let sound_path = package_root.join(relative_path);
    if has_symlink_component(&package_root, relative_path) {
        return None;
    }

    let canonical_sound_path = fs::canonicalize(&sound_path).ok()?;
    if !canonical_sound_path.starts_with(package_root.join("copet/sound")) {
        return None;
    }

    let metadata = fs::symlink_metadata(&sound_path).ok()?;
    let file_type = metadata.file_type();
    if !file_type.is_file() || file_type.is_symlink() || metadata.len() > MAX_PET_SOUND_BYTES {
        return None;
    }

    Some(canonical_sound_path.to_string_lossy().into_owned())
}

fn canonical_package_root(package_dir: &Path) -> Option<PathBuf> {
    if package_dir.is_absolute() {
        fs::canonicalize(package_dir).ok()
    } else {
        fs::canonicalize(env::current_dir().ok()?.join(package_dir)).ok()
    }
}

fn has_symlink_component(root: &Path, relative_path: &Path) -> bool {
    let mut current = root.to_path_buf();
    for component in relative_path.components() {
        let Component::Normal(part) = component else {
            return true;
        };
        current.push(part);
        let Ok(metadata) = fs::symlink_metadata(&current) else {
            return true;
        };
        if metadata.file_type().is_symlink() {
            return true;
        }
    }

    false
}

fn has_any_sound(sounds: &PetSounds) -> bool {
    sounds.interaction_sounds.click.is_some()
        || sounds.interaction_sounds.double_click.is_some()
        || sounds.interaction_sounds.petted.is_some()
        || sounds.interaction_sounds.petted_slow.is_some()
        || sounds.interaction_sounds.drag_land.is_some()
        || sounds.agent_sounds.thinking.is_some()
        || sounds.agent_sounds.editing.is_some()
        || sounds.agent_sounds.inspecting.is_some()
        || sounds.agent_sounds.awaiting_approval.is_some()
        || sounds.agent_sounds.celebrating.is_some()
        || sounds.agent_sounds.failed.is_some()
}

fn default_frame_width() -> u32 {
    DEFAULT_FRAME_WIDTH
}

fn default_frame_height() -> u32 {
    DEFAULT_FRAME_HEIGHT
}

fn default_grid_columns() -> u32 {
    DEFAULT_GRID_COLUMNS
}
