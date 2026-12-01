//! File uploads: `u-model` on `<input type="file">` uploads to `/unscripted/upload` as soon as a
//! file is chosen, and the component's field gets an [`Upload`].

use laravel::http::{Json, UploadedFile};
use laravel::prelude::*;
use laravel::storage;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Where uploads wait on the default disk until an action stores them.
const TEMPORARY: &str = "unscripted-tmp";

/// A file the browser uploaded for a component's field, waiting on the default disk until an
/// action [stores](Upload::store) it. Use it as a `pub` field, `Option<Upload>` or `Vec<Upload>`,
/// bound to `<input type="file" u-model="photo">`.
///
/// In the component's state, it's an encrypted token that names the waiting file, so the browser
/// can't point it at another file. Check what you accept before you store it: `size`,
/// `content_type` and `extension` come from the file itself, but `name` is what the browser said.
#[derive(Clone, Debug)]
pub struct Upload {
    token: String,
    file: Waiting,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Waiting {
    path: String,
    name: String,
    size: u64,
    content_type: Option<String>,
    extension: Option<String>,
}

impl Upload {
    /// The file's name, as the browser gave it. Never use it as a path.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.file.name
    }

    /// The file's size in bytes.
    #[must_use]
    pub fn size(&self) -> u64 {
        self.file.size
    }

    /// The file's type, from its first bytes, such as `image/png`. `None` for text formats.
    #[must_use]
    pub fn content_type(&self) -> Option<&str> {
        self.file.content_type.as_deref()
    }

    /// The extension for the file's type, from its first bytes, such as `png`.
    #[must_use]
    pub fn extension(&self) -> Option<&str> {
        self.file.extension.as_deref()
    }

    /// Where the file waits on the default disk.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.file.path
    }

    /// Reads the whole file.
    pub async fn bytes(&self) -> laravel::Result<Vec<u8>> {
        Ok(storage::get(&self.file.path).await?.to_vec())
    }

    /// Moves the file into `directory` on the default disk, under the random name it waited
    /// under, and returns its new path.
    pub async fn store(&self, directory: &str) -> laravel::Result<String> {
        let name = self.file.path.rsplit('/').next().unwrap_or(&self.file.path);
        self.store_as(directory, name).await
    }

    /// Moves the file to `directory/name` on the default disk, and returns that path.
    pub async fn store_as(&self, directory: &str, name: &str) -> laravel::Result<String> {
        let path = format!("{}/{name}", directory.trim_end_matches('/'));
        storage::move_to(&self.file.path, &path).await?;
        Ok(path)
    }

    /// Deletes the waiting file.
    pub async fn delete(&self) -> laravel::Result<()> {
        storage::delete(&self.file.path).await?;
        Ok(())
    }
}

impl Serialize for Upload {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.token)
    }
}

impl<'de> Deserialize<'de> for Upload {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let token = String::deserialize(deserializer)?;
        let file: Waiting = laravel::crypt::decrypt(&token).map_err(|_| D::Error::custom("that isn't a valid upload"))?;
        Ok(Self { token, file })
    }
}

#[laravel::input]
#[validate(anyone)]
pub(crate) struct Files {
    files: Vec<UploadedFile>,
}

/// `POST /unscripted/upload`: keeps the files a `u-model` file input chose, and answers a token
/// for each, which the browser sets the field to.
pub(crate) async fn upload(Valid(form): Valid<Files>) -> laravel::Result<Json<serde_json::Value>> {
    let mut tokens = Vec::new();
    for file in &form.files {
        let path = file.store(TEMPORARY).await?;
        tokens.push(laravel::crypt::encrypt(Waiting {
            path,
            name: file.client_name().to_owned(),
            size: file.size(),
            content_type: file.content_type().map(str::to_owned),
            extension: file.extension().map(str::to_owned),
        })?);
    }
    Ok(Json(serde_json::json!({ "tokens": tokens })))
}
