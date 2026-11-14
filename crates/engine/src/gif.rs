//! Writes an animated GIF: a part of a saved video, small and without sound, for
//! places that take nothing else.
use crate::reader::Viewer;
use std::{collections::HashMap, io::Write, path::Path, time::Duration};

/// Pictures a second, and the most a GIF may be wide or high.
const RATE: u32 = 15;
const SIDE: u32 = 480;

/// GIF has 256 colours at most. These are 6 levels of red, 7 of green and 6 of
/// blue, spread evenly: the eye tells greens apart best.
const LEVELS: [u32; 3] = [6, 7, 6];

/// The colour table: 252 colours, then black to fill it up.
fn palette() -> Vec<u8> {
    let mut table = Vec::with_capacity(768);
    for index in 0..256u32 {
        let (r, g, b) = (index / 42, index / 6 % 7, index % 6);
        table.extend(if index < 252 { [(r * 255 / 5) as u8, (g * 255 / 6) as u8, (b * 255 / 5) as u8] } else { [0; 3] });
    }
    table
}

/// The nearest colour of the table for each pixel. A fixed pattern of small
/// nudges ("ordered dither") turns the bands a small table makes into grain.
fn indexed(width: usize, rgba: &[u8]) -> Vec<u8> {
    const NUDGE: [[f32; 4]; 4] = [[0.0, 8.0, 2.0, 10.0], [12.0, 4.0, 14.0, 6.0], [3.0, 11.0, 1.0, 9.0], [15.0, 7.0, 13.0, 5.0]];
    rgba.chunks_exact(4)
        .enumerate()
        .map(|(i, pixel)| {
            let nudge = (NUDGE[i / width % 4][i % width % 4] - 7.5) / 16.0;
            let level = |channel: usize| {
                let steps = (LEVELS[channel] - 1) as f32;
                (pixel[channel] as f32 / 255.0 * steps + nudge + 0.5).clamp(0.0, steps) as u32
            };
            (level(0) * 42 + level(1) * 6 + level(2)) as u8
        })
        .collect()
}

/// Packs colour numbers the way GIF wants them: LZW, codes growing from 9 to 12
/// bits, cut into blocks of at most 255 bytes.
fn packed(indices: &[u8]) -> Vec<u8> {
    const CLEAR: u16 = 256;
    const END: u16 = 257;
    let (mut bits, mut held, mut count) = (Vec::new(), 0u32, 0);
    let mut put = |code: u16, size: u32| {
        held |= (code as u32) << count;
        count += size;
        while count >= 8 {
            bits.push(held as u8);
            held >>= 8;
            count -= 8;
        }
    };
    // Known runs of colours, each with the code that stands for it.
    let mut known: HashMap<(u16, u8), u16> = HashMap::new();
    let (mut next, mut size) = (END + 1, 9);
    put(CLEAR, size);
    let mut run = None;
    for &colour in indices {
        run = Some(match run {
            None => colour as u16,
            Some(so_far) => match known.get(&(so_far, colour)) {
                Some(&longer) => longer,
                None => {
                    put(so_far, size);
                    known.insert((so_far, colour), next);
                    // A code that needs another bit makes every code after it one bit longer.
                    if next == 1 << size && size < 12 {
                        size += 1;
                    }
                    next += 1;
                    // The table is full at 4096: start afresh.
                    if next == 4096 {
                        put(CLEAR, size);
                        known.clear();
                        (next, size) = (END + 1, 9);
                    }
                    colour as u16
                }
            },
        });
    }
    if let Some(last) = run {
        put(last, size);
    }
    put(END, size);
    put(0, 7);
    // The smallest code size, then the bytes in blocks, then an empty block.
    let mut blocks = vec![8];
    for block in bits.chunks(255) {
        blocks.push(block.len() as u8);
        blocks.extend_from_slice(block);
    }
    blocks.push(0);
    blocks
}

/// One GIF from pictures of the same size, shown `RATE` to the second, round and round.
fn written(into: &mut impl Write, width: u16, height: u16, pictures: impl Iterator<Item = Vec<u8>>) -> std::io::Result<usize> {
    into.write_all(b"GIF89a")?;
    into.write_all(&[width as u8, (width >> 8) as u8, height as u8, (height >> 8) as u8, 0xF7, 0, 0])?;
    into.write_all(&palette())?;
    // "Play it again, for ever."
    into.write_all(&[0x21, 0xFF, 11])?;
    into.write_all(b"NETSCAPE2.0")?;
    into.write_all(&[3, 1, 0, 0, 0])?;
    let mut count = 0;
    for rgba in pictures {
        // Hundredths of a second this picture stays: 7, 7, 6 adds up to 15 a second.
        let stay = if count % 3 == 2 { 6 } else { 7 };
        into.write_all(&[0x21, 0xF9, 4, 0, stay, 0, 0, 0])?;
        into.write_all(&[0x2C, 0, 0, 0, 0, width as u8, (width >> 8) as u8, height as u8, (height >> 8) as u8, 0])?;
        into.write_all(&packed(&indexed(width as usize, &rgba)))?;
        count += 1;
    }
    into.write_all(&[0x3B])?;
    Ok(count)
}

/// Saves the part of a video between two moments as a GIF: 15 pictures a
/// second, 480 pixels at most each way, no sound. It needs a video Windows can
/// decode (H.264 always; HEVC and AV1 only with Windows' extra codecs).
pub fn gif(source: &Path, from: Duration, to: Duration, into: &Path) -> Result<(), String> {
    let mut viewer = Viewer::open_within(source, (SIDE, SIDE)).ok_or("Windows has no decoder for this video on this PC, so it cannot be turned into a GIF")?;
    let (width, height) = viewer.size();
    let moments = (0..).map(|n| from + Duration::from_secs_f64(n as f64 / RATE as f64)).take_while(|at| *at < to);
    let made = (|| {
        let mut file = std::io::BufWriter::new(std::fs::File::create(into)?);
        let count = written(&mut file, width as u16, height as u16, moments.filter_map(|at| viewer.frame(at).map(|(_, _, rgba)| rgba)))?;
        file.flush()?;
        Ok::<usize, std::io::Error>(count)
    })();
    match made {
        Ok(count) if count > 0 => Ok(()),
        Ok(_) => {
            let _ = std::fs::remove_file(into);
            Err("That part of the video holds no pictures".to_owned())
        }
        Err(e) => {
            let _ = std::fs::remove_file(into);
            Err(format!("The GIF could not be written: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unpacks what `packed` made, the way a GIF reader does.
    fn unpacked(blocks: &[u8]) -> Vec<u8> {
        assert_eq!(blocks[0], 8);
        let (mut bytes, mut at) = (Vec::new(), 1);
        while blocks[at] != 0 {
            bytes.extend_from_slice(&blocks[at + 1..at + 1 + blocks[at] as usize]);
            at += 1 + blocks[at] as usize;
        }
        let (mut held, mut count, mut byte) = (0u32, 0, 0);
        let mut take = |size: u32| {
            while count < size {
                held |= (bytes[byte] as u32) << count;
                byte += 1;
                count += 8;
            }
            let code = held & ((1 << size) - 1);
            held >>= size;
            count -= size;
            code as usize
        };
        let (mut out, mut table, mut size, mut last): (Vec<u8>, Vec<Vec<u8>>, u32, Option<usize>) = (Vec::new(), Vec::new(), 9, None);
        loop {
            let code = take(size);
            if code == 256 {
                table = (0..258).map(|i| vec![i as u8]).collect();
                (size, last) = (9, None);
                continue;
            }
            if code == 257 {
                return out;
            }
            let run = match (table.get(code).cloned(), last) {
                (Some(run), _) => run,
                // The one code a reader can meet before it knows it: the last run plus its own first colour.
                (None, Some(last)) => [table[last].clone(), vec![table[last][0]]].concat(),
                (None, None) => panic!("an unknown first code"),
            };
            if let Some(last) = last {
                table.push([table[last].clone(), vec![run[0]]].concat());
            }
            out.extend_from_slice(&run);
            last = Some(code);
            if table.len() == (1 << size) - 1 + 1 && size < 12 {
                size += 1;
            }
        }
    }

    #[test]
    fn packing_and_unpacking_gives_the_colours_again() {
        // Flat stretches, a ramp, and enough made-up noise to fill the table and start it afresh.
        let mut seed = 7u32;
        let noise: Vec<u8> = (0..60_000).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).collect();
        for picture in [vec![5u8; 1], vec![9; 5000], (0..=255).cycle().take(3000).collect(), vec![1, 1, 1, 2, 1, 1, 1, 2, 1, 1], noise] {
            assert_eq!(unpacked(&packed(&picture)), picture, "a picture of {} pixels", picture.len());
        }
    }

    #[test]
    fn a_gif_is_laid_out_as_readers_expect() {
        let mut file = Vec::new();
        // Two 4 by 2 pictures: one red, one white.
        let pictures = [[255, 0, 0, 255].repeat(8), [255; 32].to_vec()];
        assert_eq!(written(&mut file, 4, 2, pictures.into_iter()).unwrap(), 2);
        assert_eq!(&file[..13], b"GIF89a\x04\x00\x02\x00\xF7\x00\x00");
        assert_eq!(*file.last().unwrap(), 0x3B);
        // The table holds pure red at 5 * 42 and white at its last real place.
        assert_eq!(&file[13 + 210 * 3..13 + 211 * 3], &[255, 0, 0]);
        assert_eq!(&file[13 + 251 * 3..13 + 252 * 3], &[255, 255, 255]);
        assert_eq!(file.windows(11).filter(|w| w == b"NETSCAPE2.0").count(), 1);
        assert_eq!(file.windows(3).filter(|w| *w == [0x21, 0xF9, 4]).count(), 2, "one timing note for each picture");
        // Flat colours come out as exactly their place in the table, whatever the nudge.
        assert!(indexed(4, &[255, 0, 0, 255].repeat(8)).iter().all(|&index| index == 210));
        assert!(indexed(4, &[255; 32]).iter().all(|&index| index == 251));
    }
}
