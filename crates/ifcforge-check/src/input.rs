// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! What a file is (STEP, ifcXML, a ZIP of either), and its data as a byte
//! source: in place, a stored ZIP entry in place, or a decompressed entry
//! in the spill store.

use std::io;

use ifcforge_step::spill::{MemoryStore, StoreSource};
use ifcforge_step::zip::{self, SubSource, ZipEntry};
use ifcforge_step::{ByteSource, CachedSource, Progress};

use crate::CheckOptions;

/// Bytes read to identify a file.
const HEAD: usize = 1 << 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// ISO 10303-21.
    Step,
    /// ISO 10303-28 (ifcXML).
    Xml,
    Unknown,
}

/// A ZIP archive and the entry to read.
#[derive(Debug, Clone)]
pub struct ZipInfo {
    pub entries: Vec<ZipEntry>,
    pub chosen: Option<usize>,
}

/// What a file is.
#[derive(Debug, Clone)]
pub struct Identified {
    pub zip: Option<ZipInfo>,
    /// The format of the data (inside the ZIP, if any).
    pub inner: Format,
    /// The schema named by the data, when found in its first bytes
    /// (FILE_SCHEMA, or the ifcXML namespace).
    pub schema: Option<String>,
    /// For ifcXML: the root element and its namespace.
    pub xml_root: Option<(String, String)>,
}

impl Identified {
    pub fn describe(&self) -> String {
        let inner = match self.inner {
            Format::Step => "STEP (ISO 10303-21)",
            Format::Xml => "ifcXML (ISO 10303-28)",
            Format::Unknown => "unknown",
        };
        match &self.zip {
            Some(_) => format!("ifcZIP holding {inner}"),
            None => inner.into(),
        }
    }
}

/// Whether a ZIP entry name looks like an IFC file.
pub(crate) fn is_ifc_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or("");
    !lower.ends_with('/')
        && !lower.starts_with("__macosx/")
        && !base.starts_with("._")
        && [".ifc", ".ifcxml", ".xml", ".stp", ".step", ".p21"]
            .iter()
            .any(|e| base.ends_with(e))
}

fn sniff(head: &[u8]) -> (Format, Option<String>, Option<(String, String)>) {
    let text = String::from_utf8_lossy(head);
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with("ISO-10303-21") {
        return (Format::Step, file_schema(&text), None);
    }
    if t.starts_with('<') {
        let root = crate::xml::root_of(head);
        let schema = root
            .as_ref()
            .and_then(|(name, ns)| crate::ifcxml::schema_of(name, ns, head));
        return (Format::Xml, schema, root);
    }
    (Format::Unknown, None, None)
}

/// The first name in FILE_SCHEMA((...)).
fn file_schema(text: &str) -> Option<String> {
    let upper = text.to_ascii_uppercase();
    let at = upper.find("FILE_SCHEMA")?;
    let rest = &text[at..];
    let q = rest.find('\'')?;
    let rest = &rest[q + 1..];
    let end = rest.find('\'')?;
    Some(rest[..end].trim().to_string())
}

/// Identifies a file from its first bytes (and, for a ZIP, its directory
/// and the first bytes of the chosen entry).
pub fn identify<S: ByteSource + ?Sized>(src: &S) -> io::Result<Identified> {
    let n = (src.len() as usize).min(HEAD);
    let mut head = vec![0u8; n];
    src.read_exact_at(0, &mut head)?;
    if zip::is_zip(&head) {
        let entries = zip::entries(src)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        let chosen = entries.iter().position(|e| is_ifc_name(&e.name));
        let mut id = Identified {
            zip: Some(ZipInfo {
                entries: entries.clone(),
                chosen,
            }),
            inner: Format::Unknown,
            schema: None,
            xml_root: None,
        };
        if let Some(i) = chosen {
            let mut inner = Vec::with_capacity(HEAD);
            let _ = zip::extract(
                src,
                &entries[i],
                |b| {
                    let take = (HEAD - inner.len()).min(b.len());
                    inner.extend_from_slice(&b[..take]);
                    if inner.len() >= HEAD {
                        Err("enough".into())
                    } else {
                        Ok(())
                    }
                },
                |_| {},
            );
            let (f, schema, root) = sniff(&inner);
            id.inner = f;
            id.schema = schema;
            id.xml_root = root;
        }
        return Ok(id);
    }
    let (inner, schema, xml_root) = sniff(&head);
    Ok(Identified {
        zip: None,
        inner,
        schema,
        xml_root,
    })
}

/// The data to read: the file itself, a stored ZIP entry read in place,
/// or decompressed or transcoded data in a store, read through a cache of
/// blocks (instances are read back one at a time, and a read of the spill
/// store can be costly: a browser's OPFS file).
#[derive(Debug)]
pub enum Payload<S> {
    Plain(S),
    Stored(SubSource<S>),
    Store(CachedSource<StoreSource>),
}

impl<S> Payload<S> {
    /// A store's data, with a cache of a quarter of the memory budget
    /// (1 to 16 MiB; 16 MiB with no budget).
    pub fn store(store: StoreSource, options: &CheckOptions) -> Self {
        let cache = options
            .memory_budget
            .map_or(16 << 20, |b| (b / 4).clamp(1 << 20, 16 << 20));
        Payload::Store(CachedSource::new(store, cache))
    }
}

impl<S: ByteSource> ByteSource for Payload<S> {
    fn len(&self) -> u64 {
        match self {
            Payload::Plain(s) => s.len(),
            Payload::Stored(s) => s.len(),
            Payload::Store(s) => s.len(),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Payload::Plain(s) => s.read_at(offset, buf),
            Payload::Stored(s) => s.read_at(offset, buf),
            Payload::Store(s) => s.read_at(offset, buf),
        }
    }
}

/// A store for decompressed or transcoded data: the spill store, or memory
/// when there is none and no budget.
pub(crate) fn new_store(options: &CheckOptions, what: &str) -> Result<StoreSource, String> {
    match &options.spill {
        Some(f) => f
            .make()
            .map(StoreSource::new)
            .map_err(|e| format!("cannot create a store for the {what}: {e}")),
        None if options.memory_budget.is_none() => {
            Ok(StoreSource::new(Box::new(MemoryStore::default())))
        }
        None => Err(format!(
            "the {what} does not fit in the memory budget and there is no spill store"
        )),
    }
}

/// The data of a ZIP entry: in place when stored, else decompressed to a
/// store (checking the CRC-32). Returns the bytes written to the store.
pub(crate) fn open_entry<S: ByteSource>(
    src: S,
    e: &ZipEntry,
    options: &CheckOptions,
    progress: Option<&Progress>,
) -> Result<(Payload<S>, u64), String> {
    if e.encrypted {
        return Err(format!("{} is encrypted", e.name));
    }
    if e.method == 0 {
        // Checked in one pass, then read in place.
        zip::extract(
            &src,
            e,
            |_| Ok(()),
            |n| {
                if let Some(p) = progress {
                    p.call(n)
                }
            },
        )
        .map_err(|err| err.to_string())?;
        let at = zip::data_offset(&src, e).map_err(|err| err.to_string())?;
        return Ok((Payload::Stored(SubSource::new(src, at, e.size)), 0));
    }
    let mut store = new_store(options, "decompressed data")?;
    let mut write_err = None;
    let r = zip::extract(
        &src,
        e,
        |b| {
            store.append(b).map_err(|err| {
                let m = err.to_string();
                write_err = Some(m.clone());
                m
            })
        },
        |n| {
            if let Some(p) = progress {
                p.call(n)
            }
        },
    );
    if let Some(w) = write_err {
        return Err(format!("writing the decompressed data failed: {w}"));
    }
    r.map_err(|err| err.to_string())?;
    store.finish().map_err(|err| err.to_string())?;
    let n = store.len();
    Ok((Payload::store(store, options), n))
}

/// The 1-based lines of sorted `offsets`, in one pass over the source.
pub(crate) fn lines_at<S: ByteSource + ?Sized>(
    src: &S,
    offsets: &[u64],
    progress: Option<&Progress>,
) -> io::Result<Vec<u64>> {
    let mut out = Vec::with_capacity(offsets.len());
    let mut buf = vec![0u8; 1 << 20];
    let mut line = 1u64;
    let mut at = 0u64;
    let mut next = 0;
    let len = src.len();
    while next < offsets.len() && at < len {
        let n = buf.len().min((len - at) as usize);
        src.read_exact_at(at, &mut buf[..n])?;
        let mut i = 0usize;
        while next < offsets.len() && offsets[next] < at + n as u64 {
            let upto = (offsets[next] - at) as usize;
            line += buf[i..upto].iter().filter(|&&b| b == b'\n').count() as u64;
            i = upto;
            out.push(line);
            next += 1;
        }
        line += buf[i..n].iter().filter(|&&b| b == b'\n').count() as u64;
        at += n as u64;
        if let Some(p) = progress {
            p.call(at);
        }
    }
    while out.len() < offsets.len() {
        out.push(line);
    }
    Ok(out)
}
