// QRustie — A Trusty QR Code Scanner
// Copyright (c) 2025-2026 Cannlytics
//
// Author: Keegan Skeate <https://github.com/keeganskeate>
// Created: 2/26/2026
// License: MIT License
//
// Description:
//     Production-grade QR code decoder designed for the Cannlytics
//     COA (Certificate of Analysis) pipeline. Accepts image files
//     (PNG, JPEG, BMP, TIFF, WebP) and attempts to decode any QR
//     codes found within.
//
//     Uses two decoding engines for maximum detection rate:
//       1. bardecoder — good general-purpose barcode/QR decoder
//       2. rqrr — pure Rust QR decoder with grid detection
//
//     Includes image preprocessing strategies:
//       - Standard decode at original resolution
//       - Grayscale conversion + decode
//       - Contrast-enhanced decode (thresholding)
//       - Downscaled decode (for very high-DPI images)
//
//     Output is JSON to stdout for clean integration with Python
//     via subprocess. Exit codes:
//       0 = QR code(s) found and decoded
//       1 = No QR code found (not an error — just nothing there)
//       2 = Error (bad file, invalid image, etc.)
//
// Usage:
//     # Decode a single image
//     qrustie --input image.png
//
//     # Decode with JSON output (default)
//     qrustie -i image.png
//
//     # Batch decode all images in a directory
//     qrustie -i ./images/ --batch
//
//     # Decode only the first QR found (fastest)
//     qrustie -i image.png --first-only
//
//     # Verbose output for debugging
//     qrustie -i image.png --verbose

use std::error::Error;
use std::fs;
use std::path::Path;
use std::process;

use clap::Parser;
use image::DynamicImage;
use serde::Serialize;

// ═══════════════════════════════════════════════════════════════════
// CLI Arguments
// ═══════════════════════════════════════════════════════════════════

#[derive(Parser, Debug)]
#[command(name = "qrustie")]
#[command(version = "0.2.0")]
#[command(about = "A trusty QR code scanner for the Cannlytics COA pipeline")]
#[command(long_about = "Decodes QR codes from image files (PNG, JPEG, BMP, TIFF, WebP).\n\
    Uses dual decoding engines (bardecoder + rqrr) with image preprocessing\n\
    for maximum detection rate. Outputs JSON to stdout.")]
struct Args {
    /// Input image file or directory containing images
    #[arg(short, long)]
    input: String,

    /// Process all images in directory
    #[arg(short, long, default_value_t = false)]
    batch: bool,

    /// Return only the first QR code found (fastest mode)
    #[arg(short, long, default_value_t = false)]
    first_only: bool,

    /// Verbose output to stderr (for debugging)
    #[arg(short, long, default_value_t = false)]
    verbose: bool,
}

// ═══════════════════════════════════════════════════════════════════
// Output Structures
// ═══════════════════════════════════════════════════════════════════

#[derive(Serialize, Debug)]
struct ScanResult {
    /// Path to the scanned image file.
    file: String,
    /// Whether a QR code was found.
    found: bool,
    /// Decoded QR code content(s). Empty if none found.
    data: Vec<String>,
    /// Which decoder engine succeeded.
    decoder: String,
    /// Which preprocessing strategy worked.
    strategy: String,
    /// Error message, if any.
    error: String,
}

#[derive(Serialize, Debug)]
struct BatchOutput {
    /// Total images scanned.
    total: usize,
    /// Number with QR codes found.
    found: usize,
    /// Individual results.
    results: Vec<ScanResult>,
}

// ═══════════════════════════════════════════════════════════════════
// Main Entry Point
// ═══════════════════════════════════════════════════════════════════

fn main() {
    let args = Args::parse();
    let path = Path::new(&args.input);

    if path.is_dir() && args.batch {
        // Batch mode: scan all images in directory.
        match scan_directory(path, &args) {
            Ok(output) => {
                let json = serde_json::to_string(&output)
                    .unwrap_or_else(|e| format!("{{\"error\": \"{}\"}}", e));
                println!("{}", json);
                if output.found > 0 {
                    process::exit(0);
                } else {
                    process::exit(1);
                }
            }
            Err(e) => {
                let err_result = ScanResult {
                    file: args.input.clone(),
                    found: false,
                    data: vec![],
                    decoder: String::new(),
                    strategy: String::new(),
                    error: e.to_string(),
                };
                let json = serde_json::to_string(&err_result).unwrap_or_default();
                println!("{}", json);
                process::exit(2);
            }
        }
    } else if path.is_file() {
        // Single file mode.
        let result = scan_image(path, &args);
        let json = serde_json::to_string(&result)
            .unwrap_or_else(|e| format!("{{\"error\": \"{}\"}}", e));
        println!("{}", json);
        if result.found {
            process::exit(0);
        } else if !result.error.is_empty() {
            process::exit(2);
        } else {
            process::exit(1);
        }
    } else {
        eprintln!("Error: '{}' is not a valid file or directory", args.input);
        process::exit(2);
    }
}

// ═══════════════════════════════════════════════════════════════════
// Directory Scanning
// ═══════════════════════════════════════════════════════════════════

fn scan_directory(dir: &Path, args: &Args) -> Result<BatchOutput, Box<dyn Error>> {
    let image_extensions = ["png", "jpg", "jpeg", "bmp", "tiff", "tif", "webp"];

    let mut entries: Vec<_> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| image_extensions.contains(&ext.to_lowercase().as_str()))
                .unwrap_or(false)
        })
        .collect();

    entries.sort_by_key(|e| e.path());

    if args.verbose {
        eprintln!("[qrustie] Scanning {} images in {:?}", entries.len(), dir);
    }

    let mut results = Vec::new();
    let mut found_count = 0;

    for entry in &entries {
        let result = scan_image(&entry.path(), args);
        if result.found {
            found_count += 1;
        }
        results.push(result);
    }

    Ok(BatchOutput {
        total: results.len(),
        found: found_count,
        results,
    })
}

// ═══════════════════════════════════════════════════════════════════
// Image Scanning (Core Logic)
// ═══════════════════════════════════════════════════════════════════

/// Scan a single image file for QR codes using multiple strategies.
///
/// Strategies are tried in order of speed/likelihood:
///   1. Direct decode at original resolution
///   2. Grayscale conversion + decode
///   3. High-contrast binary threshold + decode
///   4. Downscaled decode (for very high-DPI renders)
fn scan_image(path: &Path, args: &Args) -> ScanResult {
    let file_str = path.to_string_lossy().to_string();

    // Load image.
    let image = match image::open(path) {
        Ok(img) => img,
        Err(e) => {
            return ScanResult {
                file: file_str,
                found: false,
                data: vec![],
                decoder: String::new(),
                strategy: String::new(),
                error: format!("Failed to open image: {}", e),
            };
        }
    };

    // Define decoding strategies.
    let strategies: Vec<(&str, Box<dyn Fn(&DynamicImage) -> DynamicImage>)> = vec![
        ("original", Box::new(|img: &DynamicImage| img.clone())),
        ("grayscale", Box::new(|img: &DynamicImage| {
            DynamicImage::ImageLuma8(img.to_luma8())
        })),
        ("high_contrast", Box::new(|img: &DynamicImage| {
            let gray = img.to_luma8();
            // Apply Otsu-style thresholding for high contrast.
            let threshold = compute_threshold(&gray);
            let binary = image::GrayImage::from_fn(
                gray.width(), gray.height(),
                |x, y| {
                    if gray.get_pixel(x, y).0[0] > threshold {
                        image::Luma([255u8])
                    } else {
                        image::Luma([0u8])
                    }
                },
            );
            DynamicImage::ImageLuma8(binary)
        })),
        ("downscaled", Box::new(|img: &DynamicImage| {
            // Downsample to ~1000px width for high-DPI renders.
            let w = img.width();
            if w > 1500 {
                let scale = 1000.0 / w as f32;
                let new_w = (w as f32 * scale) as u32;
                let new_h = (img.height() as f32 * scale) as u32;
                img.resize(new_w, new_h, image::imageops::FilterType::Lanczos3)
            } else {
                img.clone()
            }
        })),
    ];

    // Try each strategy with each decoder.
    for (strategy_name, transform) in &strategies {
        let processed = transform(&image);

        if args.verbose {
            eprintln!(
                "[qrustie] Trying {} on {} ({}x{})",
                strategy_name,
                file_str,
                processed.width(),
                processed.height()
            );
        }

        // Try rqrr first (pure Rust, generally more reliable).
        match decode_with_rqrr(&processed) {
            Ok(data) => {
                if args.verbose {
                    eprintln!(
                        "[qrustie] ✓ rqrr/{}: Found {} QR code(s)",
                        strategy_name,
                        data.len()
                    );
                }
                return ScanResult {
                    file: file_str,
                    found: true,
                    data: if args.first_only { vec![data[0].clone()] } else { data },
                    decoder: "rqrr".to_string(),
                    strategy: strategy_name.to_string(),
                    error: String::new(),
                };
            }
            Err(_) => {}
        }

        // Try bardecoder as fallback.
        match decode_with_bardecoder(&processed) {
            Ok(data) => {
                if args.verbose {
                    eprintln!(
                        "[qrustie] ✓ bardecoder/{}: Found {} QR code(s)",
                        strategy_name,
                        data.len()
                    );
                }
                return ScanResult {
                    file: file_str,
                    found: true,
                    data: if args.first_only { vec![data[0].clone()] } else { data },
                    decoder: "bardecoder".to_string(),
                    strategy: strategy_name.to_string(),
                    error: String::new(),
                };
            }
            Err(_) => {}
        }
    }

    // No QR code found with any strategy.
    if args.verbose {
        eprintln!("[qrustie] ✗ No QR code found in {}", file_str);
    }

    ScanResult {
        file: file_str,
        found: false,
        data: vec![],
        decoder: String::new(),
        strategy: String::new(),
        error: String::new(),
    }
}

// ═══════════════════════════════════════════════════════════════════
// QR Decoding Engines
// ═══════════════════════════════════════════════════════════════════

/// Decode QR codes using the rqrr library (pure Rust).
fn decode_with_rqrr(image: &DynamicImage) -> Result<Vec<String>, Box<dyn Error>> {
    use rqrr::PreparedImage;

    let gray = image.to_luma8();
    let mut prepared = PreparedImage::prepare(gray);
    let grids = prepared.detect_grids();

    if grids.is_empty() {
        return Err("No QR code detected by rqrr".into());
    }

    let mut results = Vec::new();
    for grid in &grids {
        match grid.decode() {
            Ok((_, content)) => {
                if !content.is_empty() {
                    results.push(content);
                }
            }
            Err(_) => continue,
        }
    }

    if results.is_empty() {
        return Err("QR grids detected but decoding failed".into());
    }

    Ok(results)
}

/// Decode QR codes using the bardecoder library.
fn decode_with_bardecoder(image: &DynamicImage) -> Result<Vec<String>, Box<dyn Error>> {
    let decoder = bardecoder::default_decoder();
    let raw_results = decoder.decode(image);

    let mut results = Vec::new();
    for result in raw_results {
        if let Ok(data) = result {
            if !data.is_empty() {
                results.push(data);
            }
        }
    }

    if results.is_empty() {
        return Err("No QR code detected by bardecoder".into());
    }

    Ok(results)
}

// ═══════════════════════════════════════════════════════════════════
// Image Preprocessing Utilities
// ═══════════════════════════════════════════════════════════════════

/// Compute a threshold value for binary thresholding.
///
/// Uses a simplified Otsu method: compute the mean intensity
/// and use it as the threshold. This works well for COA documents
/// where QR codes are high-contrast black-on-white.
fn compute_threshold(gray: &image::GrayImage) -> u8 {
    let mut histogram = [0u64; 256];
    let total_pixels = (gray.width() as u64) * (gray.height() as u64);

    for pixel in gray.pixels() {
        histogram[pixel.0[0] as usize] += 1;
    }

    // Compute weighted mean.
    let mut sum: u64 = 0;
    for (i, &count) in histogram.iter().enumerate() {
        sum += (i as u64) * count;
    }
    let mean = sum / total_pixels.max(1);

    // Use mean as threshold (effective for bimodal distributions
    // like document scans with dark QR codes on white paper).
    mean as u8
}