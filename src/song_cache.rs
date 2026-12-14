//! Clone Hero's song cache (`songcache.bin`): where each install keeps it, giving installs a file
//! of their own, and turning a 1.1 cache into one 1.0.0.4080 can read so it doesn't rescan.
//!
//! The cache lives in the game's data folder, `%USERPROFILE%\AppData\LocalLow\<company>\<product>`
//! from `Clone Hero_Data\app.info` (1.0.0.4080 always uses `srylain Inc_\Clone Hero`), under the
//! name settings.ini gives as `[game] cache_file` (`songcache.bin` if none). Installs whose data
//! folders are the same and whose settings name the same file overwrite each other's cache.
//!
//! 1.1 (format 20260219) and 4080 (20221120) caches have the same header, string tables and song
//! checksum (an MD5 of the chart file). Each song's entry differs a little:
//! - 1.1 has `isSng` and explicit-lyrics flags, a 13th difficulty (6-fret keys) and three more
//!   instruments in its tracks (crowd, vocals, 6-fret keys); 4080 has none of them.
//! - 4080 keeps the song.ini `playlist`/`sub_playlist` keys, and `preview_start_time` as written
//!   (-1 for none), where 1.1 caches 0 for both none and 0. Those are read from song.ini.
//! - `.sng` songs and 1.1's built-in songs are left out: 4080 can't load them.
//! The song list checksum in the header is the MD5 of every song's checksum in order.

use std::path::{Path, PathBuf};

pub const FORMAT_11: i32 = 20260219;
pub const FORMAT_4080: i32 = 20221120;
const DEFAULT_NAME: &str = "songcache.bin";
/// Instruments 0 to 11, four difficulty bits each: all 4080 has.
const TRACKS_4080: i64 = (1 << 48) - 1;

/// Clone Hero 1.0.0.4080 (and its patched build).
pub fn is_4080(version: Option<&str>) -> bool {
    version.is_some_and(|v| v.starts_with("1.0.0.4080"))
}

/// Clone Hero 1.1, whose caches can be turned into 4080's.
pub fn is_11(version: Option<&str>) -> bool {
    version.is_some_and(|v| v.starts_with("1.1."))
}

/// The game's data folder, where the cache is.
pub fn data_folder(install_dir: &Path, version: Option<&str>) -> Option<PathBuf> {
    let local_low = directories::UserDirs::new()?.home_dir().join("AppData").join("LocalLow");
    if is_4080(version) {
        return Some(local_low.join("srylain Inc_").join("Clone Hero"));
    }
    let info = std::fs::read_to_string(install_dir.join("Clone Hero_Data").join("app.info")).unwrap_or_default();
    let mut lines = info.lines().map(str::trim);
    let company = lines.next().filter(|s| !s.is_empty()).unwrap_or("srylain Inc.");
    let product = lines.next().filter(|s| !s.is_empty()).unwrap_or("Clone Hero");
    Some(local_low.join(unity_folder_name(company)).join(unity_folder_name(product)))
}

/// Unity's folder name for a company or product: characters Windows doesn't allow in a name, and
/// a trailing dot ("srylain Inc." → "srylain Inc_"), become underscores.
fn unity_folder_name(s: &str) -> String {
    let out: String = s.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let kept = out.trim_end_matches(['.', ' ']);
    format!("{kept}{}", "_".repeat(out.len() - kept.len()))
}

/// The cache's file name from the settings in `settings_dir`.
pub fn cache_name(settings_dir: &Path) -> String {
    ini_value(&std::fs::read_to_string(settings_dir.join("settings.ini")).unwrap_or_default(), "game", "cache_file")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_NAME.to_string())
}

fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(name) = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            in_section = name.trim().eq_ignore_ascii_case(section);
            continue;
        }
        if in_section && let Some((k, v)) = t.split_once('=') && k.trim().eq_ignore_ascii_case(key) {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// Points the settings in `settings_dir` at the cache file `name`: changes `[game] cache_file`, or
/// adds it (and the file, for an install that hasn't been started yet).
pub fn set_cache_name(settings_dir: &Path, name: &str) -> Result<(), String> {
    let path = settings_dir.join("settings.ini");
    let text = match std::fs::read(&path) {
        Ok(b) => String::from_utf8(b).map_err(|_| "Its settings.ini isn't UTF-8, so it's left alone.".to_string())?,
        Err(_) => String::new(),
    };
    let nl = if text.contains("\r\n") || text.is_empty() { "\r\n" } else { "\n" };
    let mut out: Vec<String> = Vec::new();
    let (mut in_game, mut done) = (false, false);
    for line in text.lines() {
        let t = line.trim();
        if let Some(sec) = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            if in_game && !done {
                // Before the blank lines that end [game].
                let at = out.iter().rposition(|l| !l.trim().is_empty()).map_or(out.len(), |i| i + 1);
                out.insert(at, format!("cache_file = {name}"));
                done = true;
            }
            in_game = sec.trim().eq_ignore_ascii_case("game");
        } else if in_game && t.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("cache_file")) {
            if !done {
                out.push(format!("cache_file = {name}"));
                done = true;
            }
            continue;
        }
        out.push(line.to_string());
    }
    if !done {
        if in_game {
            let at = out.iter().rposition(|l| !l.trim().is_empty()).map_or(out.len(), |i| i + 1);
            out.insert(at, format!("cache_file = {name}"));
        } else {
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push("[game]".into());
            out.push(format!("cache_file = {name}"));
        }
    }
    std::fs::create_dir_all(settings_dir).map_err(|e| e.to_string())?;
    let mut s = out.join(nl);
    s.push_str(nl);
    std::fs::write(&path, s).map_err(|e| format!("Couldn't save settings.ini: {e}"))
}

/// A cache file name in `folder` that no file there has and no name in `taken` is: songcache1.bin,
/// songcache2.bin...
pub fn free_name(folder: &Path, taken: &[String]) -> String {
    (1..)
        .map(|n| format!("songcache{n}.bin"))
        .find(|n| !taken.iter().any(|t| t.eq_ignore_ascii_case(n)) && !folder.join(n).exists())
        .expect("a free name")
}

/// The format number a cache starts with.
pub fn format(path: &Path) -> Option<i32> {
    use std::io::Read;
    let mut b = [0u8; 4];
    std::fs::File::open(path).ok()?.read_exact(&mut b).ok()?;
    Some(i32::from_le_bytes(b))
}

/// Whether `dest` (4080's cache) is older than `src` (1.1's), or not a 4080 cache at all.
pub fn out_of_date(src: &Path, dest: &Path) -> bool {
    if format(dest) != Some(FORMAT_4080) {
        return true;
    }
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (time(src), time(dest)) {
        (Some(s), Some(d)) => s > d,
        _ => true,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    pub songs: usize,
    pub left_out: usize,
    /// song.ini files read (the rest were unchanged since the last conversion).
    pub read: usize,
}

/// Writes 1.1's cache `src` as a 4080 cache at `dest`, keeping only songs in `songs_folders` (all,
/// if it lists none). The cache that was at `dest` is kept as `<name>.bak`.
/// `progress` is told songs done of how many as it goes.
pub fn convert_file(src: &Path, dest: &Path, songs_folders: &[String], progress: &(dyn Fn(usize, usize) + Sync)) -> Result<Converted, String> {
    let bytes = std::fs::read(src).map_err(|e| format!("Couldn't read {}: {e}", src.display()))?;
    // The cache being replaced: songs whose files haven't changed since keep what it says.
    let old = std::fs::read(dest).unwrap_or_default();
    let (out, done) = convert(&bytes, songs_folders, &old, &|folder| read_ini(&Path::new(folder).join("song.ini")), progress)?;
    if dest.is_file() {
        let mut bak = dest.as_os_str().to_owned();
        bak.push(".bak");
        std::fs::copy(dest, PathBuf::from(bak)).map_err(|e| format!("Couldn't back up the old cache: {e}"))?;
    }
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".new");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, out).map_err(|e| format!("Couldn't write the song cache: {e}"))?;
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Couldn't replace the song cache (is Clone Hero running?): {e}")
    })?;
    Ok(done)
}

/// What 4080 reads from a song's song.ini that 1.1 doesn't cache.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct IniBits {
    pub preview: Option<i32>,
    pub playlist: String,
    pub sub_playlist: String,
}

fn read_ini(path: &Path) -> IniBits {
    let Ok(b) = std::fs::read(path) else { return IniBits::default() };
    let text = match String::from_utf8(b.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&b).to_vec()) {
        Ok(s) => s,
        Err(e) => e.into_bytes().iter().map(|&c| c as char).collect(), // Latin-1
    };
    // The first value of a key wins, as in 4080.
    let mut bits = IniBits::default();
    let (mut seen_preview, mut seen_playlist, mut seen_sub) = (false, false, false);
    let mut in_song = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(sec) = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            in_song = sec.trim().eq_ignore_ascii_case("song");
            continue;
        }
        let Some((k, v)) = t.split_once('=').filter(|_| in_song) else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match k.as_str() {
            "preview_start_time" if !seen_preview => {
                seen_preview = true;
                bits.preview = v.parse().ok();
            }
            "playlist" if !seen_playlist => {
                seen_playlist = true;
                bits.playlist = v.to_lowercase();
            }
            "sub_playlist" if !seen_sub => {
                seen_sub = true;
                bits.sub_playlist = v.to_lowercase();
            }
            _ => {}
        }
    }
    bits
}

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.d.get(self.p..self.p + n).ok_or("The song cache ends early.")?;
        self.p += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    /// A .NET BinaryWriter string: 7-bit length, then UTF-8.
    fn string(&mut self) -> Result<&'a str, String> {
        let (mut n, mut shift) = (0usize, 0);
        loop {
            let b = self.u8()?;
            n |= ((b & 0x7f) as usize) << shift;
            shift += 7;
            if b < 0x80 {
                break;
            }
            if shift > 28 {
                return Err("The song cache has a bad string.".into());
            }
        }
        std::str::from_utf8(self.take(n)?).map_err(|_| "The song cache has a bad string.".to_string())
    }
}

fn put_string(out: &mut Vec<u8>, s: &str) {
    let mut n = s.len();
    while n >= 0x80 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
    out.extend_from_slice(s.as_bytes());
}

/// The conversion itself. `ini` gives what a song's song.ini says, by song folder.
/// `old` is the 4080 cache being replaced (empty if none): a song whose song.ini and chart have
/// the same times there keeps the song.ini values it has, so only changed songs' song.ini are
/// read, and those on several threads at once.
pub fn convert(
    src: &[u8],
    songs_folders: &[String],
    old: &[u8],
    ini: &(dyn Fn(&str) -> IniBits + Sync),
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<(Vec<u8>, Converted), String> {
    let mut r = Reader { d: src, p: 0 };
    let format = r.i32()?;
    if format != FORMAT_11 {
        return Err(format!("That song cache isn't one from Clone Hero 1.1 (its format is {format})."));
    }
    r.take(16)?;
    let mut out = Vec::with_capacity(src.len());
    out.extend_from_slice(&FORMAT_4080.to_le_bytes());
    out.extend_from_slice(&[0; 16]); // the song list checksum, filled in at the end
    for _ in 0..7 {
        let kind = r.u8()?;
        let count = r.i32()?;
        out.push(kind);
        out.extend_from_slice(&count.to_le_bytes());
        for _ in 0..count.max(0) {
            put_string(&mut out, r.string()?);
        }
    }
    let count_at = out.len();
    out.extend_from_slice(&[0; 4]);
    let prefixes: Vec<String> = songs_folders
        .iter()
        .map(|f| {
            let mut f = f.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
            f.push('\\');
            f
        })
        .collect();
    // First pass: the songs to keep.
    struct Entry<'a> {
        folder: &'a str,
        times: &'a [u8],
        chart: &'a str,
        meta: &'a [u8],
        tracks: i64,
        lyrics: u8,
        intensities: &'a [u8],
        preview: i32,
        icon: &'a str,
        album: i16,
        playlist_track: i16,
        flags: &'a [u8],
        length: i32,
        date: i64,
        checksum: &'a [u8],
    }
    let total = r.i32()?.max(0) as usize;
    let mut entries: Vec<Entry> = Vec::with_capacity(total);
    let mut left_out = 0usize;
    for _ in 0..total {
        let folder = r.string()?;
        let times = r.take(16)?;
        let chart = r.string()?;
        let enc = r.u8()? != 0;
        let sng = r.u8()? != 0;
        let meta = r.take(28)?;
        let tracks = r.i64()?;
        let lyrics = r.u8()?;
        let intensities = r.take(13)?;
        let preview = r.i32()?;
        let icon = r.string()?;
        let (album, playlist_track) = (r.i16()?, r.i16()?);
        let flags = r.take(4)?; // modchart, video, force pro drums, force five lane
        r.u8()?; // explicit lyrics
        let length = r.i32()?;
        let date = r.i64()?;
        let checksum = r.take(16)?;
        let in_folders = prefixes.is_empty() || {
            let f = format!("{}\\", folder.trim_end_matches('\\').to_lowercase());
            prefixes.iter().any(|p| f.starts_with(p.as_str()))
        };
        if enc || sng || !in_folders {
            left_out += 1;
            continue;
        }
        entries.push(Entry { folder, times, chart, meta, tracks, lyrics, intensities, preview, icon, album, playlist_track, flags, length, date, checksum });
    }
    if r.p != src.len() {
        return Err("The song cache has more in it than expected.".into());
    }

    // Second pass: what each song's song.ini says. Unchanged songs keep the old cache's values;
    // the rest are read, spread over several threads (reading them is nearly all the time).
    let known = previous(old);
    let mut bits: Vec<Option<IniBits>> = entries
        .iter()
        .map(|e| known.get(&e.folder.to_lowercase()).filter(|(t, _)| t.as_slice() == e.times).map(|(_, b)| b.clone()))
        .collect();
    let todo: Vec<usize> = (0..entries.len()).filter(|&i| bits[i].is_none()).collect();
    let read = todo.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    progress(0, read);
    if !todo.is_empty() {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 16);
        let chunk = todo.len().div_ceil(threads);
        let results: Vec<Vec<(usize, IniBits)>> = std::thread::scope(|sc| {
            let handles: Vec<_> = todo
                .chunks(chunk)
                .map(|part| {
                    let (entries, done) = (&entries, &done);
                    sc.spawn(move || {
                        part.iter()
                            .map(|&i| {
                                let b = ini(entries[i].folder);
                                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                                if n % 200 == 0 {
                                    progress(n, read);
                                }
                                (i, b)
                            })
                            .collect()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });
        for (i, b) in results.into_iter().flatten() {
            bits[i] = Some(b);
        }
    }
    progress(read, read);

    // Third pass: write them out.
    let mut sums = Vec::with_capacity(entries.len() * 16);
    for (e, b) in entries.iter().zip(&bits) {
        let b = b.clone().unwrap_or_default();
        // 1.1 caches 0 both for "no preview time" and for 0; song.ini says which.
        let preview = if e.preview == 0 { b.preview.unwrap_or(-1) } else { e.preview };
        put_string(&mut out, e.folder);
        out.extend_from_slice(e.times);
        put_string(&mut out, e.chart);
        out.push(0);
        out.extend_from_slice(e.meta);
        out.extend_from_slice(&(e.tracks & TRACKS_4080).to_le_bytes());
        out.push(e.lyrics);
        out.extend_from_slice(&e.intensities[..12]);
        out.extend_from_slice(&preview.to_le_bytes());
        put_string(&mut out, e.icon);
        out.extend_from_slice(&e.album.to_le_bytes());
        out.extend_from_slice(&e.playlist_track.to_le_bytes());
        out.extend_from_slice(e.flags);
        out.extend_from_slice(&e.length.to_le_bytes());
        out.extend_from_slice(&e.date.to_le_bytes());
        put_string(&mut out, &b.playlist);
        put_string(&mut out, &b.sub_playlist);
        out.extend_from_slice(e.checksum);
        sums.extend_from_slice(e.checksum);
    }
    let songs = entries.len();
    out[count_at..count_at + 4].copy_from_slice(&(songs as i32).to_le_bytes());
    out[4..20].copy_from_slice(&md5(&sums));
    Ok((out, Converted { songs, left_out, read }))
}

/// What a 4080 cache already says about each song (by lower-cased folder): its song.ini and chart
/// times, and the song.ini values a conversion took from it. Empty if it isn't a 4080 cache.
fn previous(old: &[u8]) -> std::collections::HashMap<String, ([u8; 16], IniBits)> {
    let mut map = std::collections::HashMap::new();
    let mut r = Reader { d: old, p: 0 };
    let read = |r: &mut Reader, map: &mut std::collections::HashMap<String, ([u8; 16], IniBits)>| -> Result<(), String> {
        if r.i32()? != FORMAT_4080 {
            return Ok(());
        }
        r.take(16)?;
        for _ in 0..7 {
            r.u8()?;
            for _ in 0..r.i32()?.max(0) {
                r.string()?;
            }
        }
        for _ in 0..r.i32()?.max(0) {
            let folder = r.string()?.to_lowercase();
            let times: [u8; 16] = r.take(16)?.try_into().unwrap();
            r.string()?; // chart name
            r.take(1 + 28 + 8 + 1 + 12)?;
            let preview = r.i32()?;
            r.string()?; // icon
            r.take(2 + 2 + 4 + 4 + 8)?;
            let (playlist, sub_playlist) = (r.string()?.to_string(), r.string()?.to_string());
            r.take(16)?;
            map.insert(folder, (times, IniBits { preview: Some(preview), playlist, sub_playlist }));
        }
        Ok(())
    };
    if read(&mut r, &mut map).is_err() {
        map.clear(); // a broken cache: read every song.ini instead
    }
    map
}

fn md5(data: &[u8]) -> [u8; 16] {
    use md5::Digest;
    md5::Md5::digest(data).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TL_CACHE_SRC (a 1.1 cache) → TL_CACHE_DEST, for checking against a real 4080 by hand.
    #[test]
    #[ignore]
    fn convert_a_real_cache() {
        let (Ok(src), Ok(dest)) = (std::env::var("TL_CACHE_SRC"), std::env::var("TL_CACHE_DEST")) else { return };
        let done = convert_file(Path::new(&src), Path::new(&dest), &[], &|_, _| {}).unwrap();
        println!("{done:?}");
    }

    /// TL_CACHE_SRC: times a real conversion, with and without reading song.ini, writing nothing.
    #[test]
    #[ignore]
    fn time_a_real_conversion() {
        let Ok(src) = std::env::var("TL_CACHE_SRC") else { return };
        let t = std::time::Instant::now();
        let bytes = std::fs::read(&src).unwrap();
        let read = t.elapsed();
        let t = std::time::Instant::now();
        let (_, done) = convert(&bytes, &[], &[], &|_| IniBits::default(), &|_, _| {}).unwrap();
        let no_ini = t.elapsed();
        let t = std::time::Instant::now();
        let (first, _) = convert(&bytes, &[], &[], &|f| read_ini(&Path::new(f).join("song.ini")), &|_, _| {}).unwrap();
        let with_ini = t.elapsed();
        let t = std::time::Instant::now();
        let (again, d2) = convert(&bytes, &[], &first, &|f| read_ini(&Path::new(f).join("song.ini")), &|_, _| {}).unwrap();
        let reuse = t.elapsed();
        assert_eq!(first, again, "reusing the old cache must give the same bytes");
        println!("{} songs: read cache {read:?}, convert without song.ini {no_ini:?}, reading every song.ini {with_ini:?}, again from that cache {reuse:?} ({} read)", done.songs, d2.read);
    }

    #[test]
    fn md5_matches_known_values() {
        let hex = |b: [u8; 16]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(hex(md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(md5(b"The quick brown fox jumps over the lazy dog")), "9e107d9d372bb6826bd81d3542a419d6");
    }

    #[test]
    fn folder_names_like_unity() {
        assert_eq!(unity_folder_name("srylain Inc."), "srylain Inc_");
        assert_eq!(unity_folder_name("Clone Hero"), "Clone Hero");
        assert_eq!(unity_folder_name("CH Testbed"), "CH Testbed");
    }

    #[test]
    fn cache_names_in_settings() {
        let d = std::env::temp_dir().join(format!("truss-launcher-cachename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(cache_name(&d), "songcache.bin");
        // No settings yet: a file with just the name, which the game fills in when it starts.
        set_cache_name(&d, "songcache2.bin").unwrap();
        assert_eq!(std::fs::read_to_string(d.join("settings.ini")).unwrap(), "[game]\r\ncache_file = songcache2.bin\r\n");
        std::fs::write(d.join("settings.ini"), "[audio]\r\nx = 1\r\n\r\n[game]\r\nnote_speed = 9\r\ncache_file = songcache.bin\r\nfps = 240\r\n\r\n[video]\r\n").unwrap();
        set_cache_name(&d, "songcache3.bin").unwrap();
        assert_eq!(cache_name(&d), "songcache3.bin");
        assert_eq!(std::fs::read_to_string(d.join("settings.ini")).unwrap(), "[audio]\r\nx = 1\r\n\r\n[game]\r\nnote_speed = 9\r\ncache_file = songcache3.bin\r\nfps = 240\r\n\r\n[video]\r\n");
        std::fs::write(d.join("settings.ini"), "[game]\r\nnote_speed = 9\r\n\r\n[video]\r\nfps = 1\r\n").unwrap();
        set_cache_name(&d, "songcache4.bin").unwrap();
        assert_eq!(std::fs::read_to_string(d.join("settings.ini")).unwrap(), "[game]\r\nnote_speed = 9\r\ncache_file = songcache4.bin\r\n\r\n[video]\r\nfps = 1\r\n");
        std::fs::write(d.join("songcache1.bin"), "x").unwrap();
        assert_eq!(free_name(&d, &["songcache2.bin".into()]), "songcache3.bin");
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn s(out: &mut Vec<u8>, v: &str) {
        put_string(out, v)
    }

    /// A 1.1 cache with three songs: a normal one, a .sng and one outside the songs folders.
    fn cache_11() -> Vec<u8> {
        let mut c = FORMAT_11.to_le_bytes().to_vec();
        c.extend_from_slice(&[9; 16]);
        for t in 0..7u8 {
            c.push(t);
            c.extend_from_slice(&1i32.to_le_bytes());
            s(&mut c, &format!("v{t}"));
        }
        c.extend_from_slice(&3i32.to_le_bytes());
        for (folder, sng, preview) in [("c:\\songs\\a", false, 0), ("c:\\songs\\b.sng", true, 0), ("d:\\other\\c", false, 5000)] {
            s(&mut c, folder);
            c.extend_from_slice(&[1; 16]);
            s(&mut c, &format!("{folder}\\notes.chart"));
            c.push(0);
            c.push(sng as u8);
            c.extend_from_slice(&[0; 28]);
            c.extend_from_slice(&(-1i64).to_le_bytes());
            c.push(1);
            c.extend_from_slice(&[3; 13]);
            c.extend_from_slice(&(preview as i32).to_le_bytes());
            s(&mut c, "icon");
            c.extend_from_slice(&4i16.to_le_bytes());
            c.extend_from_slice(&16000i16.to_le_bytes());
            c.extend_from_slice(&[0, 0, 1, 0]);
            c.push(1); // explicit
            c.extend_from_slice(&1234i32.to_le_bytes());
            c.extend_from_slice(&99i64.to_le_bytes());
            c.extend_from_slice(&[0xAB; 16]);
        }
        c
    }

    #[test]
    fn converts_a_11_cache() {
        let ini = |folder: &str| IniBits { preview: (folder == "c:\\songs\\a").then_some(-1), playlist: "pack".into(), sub_playlist: String::new() };
        let (out, done) = convert(&cache_11(), &["C:\\Songs\\".into()], &[], &ini, &|_, _| {}).unwrap();
        assert_eq!(done, Converted { songs: 1, left_out: 2, read: 1 });
        let mut r = Reader { d: &out, p: 0 };
        assert_eq!(r.i32().unwrap(), FORMAT_4080);
        assert_eq!(r.take(16).unwrap(), md5(&[0xAB; 16]));
        for t in 0..7u8 {
            assert_eq!((r.u8().unwrap(), r.i32().unwrap(), r.string().unwrap()), (t, 1, format!("v{t}").as_str()));
        }
        assert_eq!(r.i32().unwrap(), 1);
        assert_eq!(r.string().unwrap(), "c:\\songs\\a");
        r.take(16).unwrap();
        assert_eq!(r.string().unwrap(), "c:\\songs\\a\\notes.chart");
        assert_eq!(r.u8().unwrap(), 0);
        r.take(28).unwrap();
        assert_eq!(r.i64().unwrap(), TRACKS_4080);
        assert_eq!(r.u8().unwrap(), 1);
        assert_eq!(r.take(12).unwrap(), &[3; 12]);
        assert_eq!(r.i32().unwrap(), -1, "preview from song.ini");
        assert_eq!(r.string().unwrap(), "icon");
        assert_eq!((r.i16().unwrap(), r.i16().unwrap()), (4, 16000));
        assert_eq!(r.take(4).unwrap(), &[0, 0, 1, 0]);
        assert_eq!(r.i32().unwrap(), 1234);
        assert_eq!(r.i64().unwrap(), 99);
        assert_eq!((r.string().unwrap(), r.string().unwrap()), ("pack", ""));
        assert_eq!(r.take(16).unwrap(), &[0xAB; 16]);
        assert_eq!(r.p, out.len());

        // Converting again over that cache: nothing changed, so no song.ini is read, same bytes.
        let never = |_: &str| -> IniBits { panic!("song.ini read for an unchanged song") };
        let (again, d2) = convert(&cache_11(), &["C:\\Songs\\".into()], &out, &never, &|_, _| {}).unwrap();
        assert_eq!((again, d2.read), (out.clone(), 0));
        // A song whose times changed is read again.
        let mut changed = cache_11();
        let at = changed.windows(10).position(|w| w == b"c:\\songs\\a").unwrap() + 10;
        changed[at] ^= 1;
        assert_eq!(convert(&changed, &["C:\\Songs\\".into()], &out, &ini, &|_, _| {}).unwrap().1.read, 1);

        // No songs folders: every song 4080 can load.
        assert_eq!(convert(&cache_11(), &[], &[], &ini, &|_, _| {}).unwrap().1, Converted { songs: 2, left_out: 1, read: 2 });
        // Not a 1.1 cache.
        assert!(convert(&FORMAT_4080.to_le_bytes(), &[], &[], &ini, &|_, _| {}).is_err());
    }
}
