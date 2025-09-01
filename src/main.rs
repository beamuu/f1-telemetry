use anyhow::Result;
use byteorder::{ByteOrder, LittleEndian};
use chrono::{DateTime, Utc};
use clap::Parser;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use tokio::net::UdpSocket;
use tokio::signal;
mod packets;
use packets::{parse_header as parse_full_header, parse_body as parse_packet_body, PacketBody};

/// CLI arguments for the F1 telemetry logger
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Interface to bind to
    #[arg(long, default_value = "0.0.0.0")]
    iface: String,

    /// Port to listen on
    #[arg(long, default_value = "20777")]
    port: u16,

    /// Pretty print JSON output
    #[arg(long, default_value = "false")]
    pretty: bool,

    /// Filter to show only specific packet types (comma-separated IDs, e.g., "6" for CarTelemetry, "0,6" for Motion+CarTelemetry)
    #[arg(long)]
    filter: Option<String>,

    /// Output packets raw (hex) without attempting to parse the F1 header
    #[arg(long, default_value = "false")]
    raw: bool,
    
    /// Directory to write per-lap logs (creates folders track-<timestamp>-lap-<n>/PacketName.log)
    #[arg(long)]
    laps_out: Option<String>,
}

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::collections::HashMap;

/// Holds state for per-lap logging
struct LapLogger {
    enabled: bool,
    base_prefix: Option<String>, // trackslug-<startIso>
    track_slug: Option<String>,
    current_lap: Option<u8>,
    lap_dir: Option<PathBuf>,
    files: HashMap<String, File>, // packetName -> file
    out_root: Option<PathBuf>,
}

impl LapLogger {
    fn new(out: Option<String>) -> Self {
        Self { enabled: out.is_some(), base_prefix: None, track_slug: None, current_lap: None, lap_dir: None, files: HashMap::new(), out_root: out.map(PathBuf::from) }
    }

    fn set_track_if_needed(&mut self, track_id: i8, timestamp: DateTime<Utc>) {
        if self.track_slug.is_some() { return; }
        let slug = track_id_to_slug(track_id).to_string();
        let iso = timestamp.to_rfc3339();
        let safe_iso = iso.replace(':', "-");
        self.base_prefix = Some(format!("{}-{}", slug, safe_iso));
        self.track_slug = Some(slug);
    }

    fn rotate_lap(&mut self, new_lap: u8) -> anyhow::Result<()> {
        if !self.enabled { return Ok(()); }
        let base = match &self.base_prefix { Some(b) => b.clone(), None => return Ok(()), };
        let root = match &self.out_root { Some(r) => r.clone(), None => PathBuf::from("."), };
        let dir = root.join(format!("{}-lap-{}", base, new_lap));
        std::fs::create_dir_all(&dir)?;
        self.files.clear();
        self.lap_dir = Some(dir);
        self.current_lap = Some(new_lap);
        Ok(())
    }

    fn log_packet(&mut self, packet_name: &str, line: &str) -> anyhow::Result<()> {
        if !self.enabled { return Ok(()); }
        if self.lap_dir.is_none() { return Ok(()); }
        let dir = self.lap_dir.as_ref().unwrap();
        let file = self.files.entry(packet_name.to_string()).or_insert_with(|| {
            let path = dir.join(format!("{}.log", packet_name));
            OpenOptions::new().create(true).append(true).open(path).unwrap()
        });
        use std::io::Write;
        writeln!(file, "{}", line)?;
        Ok(())
    }
}

/// Map track id (from Session packet) to slug (partial list; unknown returns track-<id>)
fn track_id_to_slug(track_id: i8) -> &'static str {
    match track_id {
        0 => "melbourne",
        1 => "paul-ricard",
        2 => "shanghai",
        3 => "sakhir",
        4 => "catalunya",
        5 => "monaco",
        6 => "montreal",
        7 => "silverstone",
        8 => "hockenheim",
        9 => "hungaroring",
        10 => "spa",
        11 => "monza",
        12 => "singapore",
        13 => "suzuka",
        14 => "abudhabi",
        15 => "texas",
        16 => "brazil",
        17 => "austria",
        18 => "sochi",
        19 => "mexico",
        20 => "baku",
        21 => "sakhir-short",
        22 => "silverstone-short",
        23 => "texas-short",
        24 => "suzuka-short",
        25 => "hanoi",
        26 => "zandvoort",
        27 => "imola",
        28 => "portimao",
        29 => "jeddah",
        30 => "miami",
        31 => "vegas",
        32 => "losail",
        _ => "track-unknown",
    }
}

/// F1 telemetry packet header structure.
/// Supports both legacy (pre-2025, 24 bytes) and 2025 spec (29 bytes).
#[derive(Debug, Clone)]
struct F1Header {
    packet_format: u16,
    game_year: Option<u8>,              // 2025+ only
    game_major_version: u8,
    game_minor_version: u8,
    packet_version: u8,
    packet_id: u8,
    session_uid: u64,
    session_time: f32,
    frame_identifier: u32,
    overall_frame_identifier: Option<u32>, // 2025+ only
    player_car_index: u8,
    secondary_player_car_index: u8,
    header_len: usize,
}

/// JSON log record for telemetry data
#[derive(Serialize, Deserialize, Debug)]
struct LogRecord {
    ts: DateTime<Utc>,
    src: String,
    bytes: usize,
    #[serde(rename = "parsedHeader")]
    parsed_header: bool,
    #[serde(rename = "packetFormat")]
    packet_format: Option<u16>,
    #[serde(rename = "gameVersion")]
    game_version: Option<String>,
    #[serde(rename = "packetVersion")]
    packet_version: Option<u8>,
    #[serde(rename = "packetId")]
    packet_id: Option<u8>,
    #[serde(rename = "packetName")]
    packet_name: Option<String>,
    #[serde(rename = "sessionUID")]
    session_uid: Option<u64>,
    #[serde(rename = "sessionTime")]
    session_time: Option<f32>,
    frame: Option<u32>,
    #[serde(rename = "playerCarIndex")]
    player_car_index: Option<u8>,
    note: Option<String>,
    #[serde(rename = "carTelemetry", skip_serializing_if = "Option::is_none")]
    car_telemetry: Option<CarTelemetrySummary>,
    #[serde(rename = "rawHex", skip_serializing_if = "Option::is_none")]
    raw_hex: Option<String>,
    #[serde(rename = "overallFrame", skip_serializing_if = "Option::is_none")]
    overall_frame_identifier: Option<u32>,
}

/// Minimal subset of Car Telemetry parsed for the player's car (packetId 6)
#[derive(Serialize, Deserialize, Debug)]
struct CarTelemetrySummary {
    #[serde(rename = "speedKph")] speed_kph: u16,
    #[serde(rename = "throttlePct")] throttle_pct: u8,   // 0-100
    #[serde(rename = "steerPct")] steer_pct: i8,         // -100 (left) to 100 (right)
    #[serde(rename = "brakePct")] brake_pct: u8,         // 0-100
    #[serde(rename = "gear")] gear: i8,                  // -1 = R, 0 = N, 1-8 gears
    #[serde(rename = "engineRPM")] engine_rpm: u16,
    #[serde(rename = "drs")] drs: u8,                    // 0 off, 1 on
    #[serde(rename = "revLightsPct")] rev_lights_pct: u8,
}

/// Parse F1 telemetry header from UDP packet buffer.
/// Detects 2025 spec (29 bytes) vs legacy (24 bytes) based on available length and packet_format.
fn parse_f1_header(buffer: &[u8]) -> Result<F1Header> {
    const LEGACY_LEN: usize = 24; // pre-2025
    const SPEC2025_LEN: usize = 29; // 2025
    if buffer.len() < LEGACY_LEN { anyhow::bail!("Buffer too short for F1 header"); }

    let packet_format = LittleEndian::read_u16(&buffer[0..2]);
    if buffer.len() >= SPEC2025_LEN && packet_format >= 2025 {
        let game_year = buffer[2];
        let game_major_version = buffer[3];
        let game_minor_version = buffer[4];
        let packet_version = buffer[5];
        let packet_id = buffer[6];
        let session_uid = LittleEndian::read_u64(&buffer[7..15]);
        let session_time = LittleEndian::read_f32(&buffer[15..19]);
        let frame_identifier = LittleEndian::read_u32(&buffer[19..23]);
        let overall_frame_identifier = LittleEndian::read_u32(&buffer[23..27]);
        let player_car_index = buffer[27];
        let secondary_player_car_index = buffer[28];
        return Ok(F1Header { packet_format, game_year: Some(game_year), game_major_version, game_minor_version, packet_version, packet_id, session_uid, session_time, frame_identifier, overall_frame_identifier: Some(overall_frame_identifier), player_car_index, secondary_player_car_index, header_len: SPEC2025_LEN });
    }

    // Legacy layout
    let game_major_version = buffer[2];
    let game_minor_version = buffer[3];
    let packet_version = buffer[4];
    let packet_id = buffer[5];
    let session_uid = LittleEndian::read_u64(&buffer[6..14]);
    let session_time = LittleEndian::read_f32(&buffer[14..18]);
    let frame_identifier = LittleEndian::read_u32(&buffer[18..22]);
    let player_car_index = buffer[22];
    let secondary_player_car_index = buffer[23];
    Ok(F1Header { packet_format, game_year: None, game_major_version, game_minor_version, packet_version, packet_id, session_uid, session_time, frame_identifier, overall_frame_identifier: None, player_car_index, secondary_player_car_index, header_len: LEGACY_LEN })
}

/// Map packet ID to human-readable name
fn packet_id_to_name(packet_id: u8) -> &'static str {
    match packet_id {
        0 => "Motion",
        1 => "Session",
        2 => "LapData",
        3 => "Event",
        4 => "Participants",
        5 => "CarSetups",
        6 => "CarTelemetry",
        7 => "CarStatus",
        8 => "FinalClassification",
        9 => "LobbyInfo",
        10 => "CarDamage",
        11 => "SessionHistory",
        12 => "TyreSets",
        13 => "MotionEx",
    14 => "TimeTrial",
    15 => "LapPositions",
        _ => "Unknown",
    }
}

/// Create a log record from received UDP packet
fn create_log_record(buffer: &[u8], src_addr: SocketAddr, timestamp: DateTime<Utc>) -> LogRecord {
    match parse_f1_header(buffer) {
        Ok(header) => {
            let car_telemetry = if header.packet_id == 6 { decode_player_car_telemetry(buffer, &header) } else { None };
            LogRecord {
                ts: timestamp,
                src: src_addr.to_string(),
                bytes: buffer.len(),
                parsed_header: true,
                packet_format: Some(header.packet_format),
                game_version: Some(match header.game_year { Some(year) => format!("{}.{:02}.{:02}", year, header.game_major_version, header.game_minor_version), None => format!("{}.{}", header.game_major_version, header.game_minor_version) }),
                packet_version: Some(header.packet_version),
                packet_id: Some(header.packet_id),
                packet_name: Some(packet_id_to_name(header.packet_id).to_string()),
                session_uid: Some(header.session_uid),
                session_time: Some(header.session_time),
                frame: Some(header.frame_identifier),
                player_car_index: Some(header.player_car_index),
                note: None,
                car_telemetry,
                raw_hex: None,
                overall_frame_identifier: header.overall_frame_identifier,
            }
        }
        Err(e) => LogRecord {
            ts: timestamp,
            src: src_addr.to_string(),
            bytes: buffer.len(),
            parsed_header: false,
            packet_format: None,
            game_version: None,
            packet_version: None,
            packet_id: None,
            packet_name: None,
            session_uid: None,
            session_time: None,
            frame: None,
            player_car_index: None,
            note: Some(format!("Parse error: {}", e)),
            car_telemetry: None,
            raw_hex: None,
            overall_frame_identifier: None,
        }
    }
}

/// Decode a minimal subset of CarTelemetryData for the player's car (packet 6)
fn decode_player_car_telemetry(buffer: &[u8], header: &F1Header) -> Option<CarTelemetrySummary> {
    // Determine header length (2025 vs legacy) to locate start of telemetry array
    let header_size = header.header_len;
    const CAR_TELEMETRY_DATA_SIZE: usize = 60; // confirmed by spec
    let player_index = header.player_car_index as usize;
    let start = header_size + player_index * CAR_TELEMETRY_DATA_SIZE;
    let need = start + CAR_TELEMETRY_DATA_SIZE; // ensure full struct for robustness
    if buffer.len() < need { return None; }
    let s = &buffer[start..start+60];

    // Offsets per 2025 CarTelemetryData spec
    let speed_kph = LittleEndian::read_u16(&s[0..2]);
    let throttle = LittleEndian::read_f32(&s[2..6]);
    let steer = LittleEndian::read_f32(&s[6..10]);
    let brake = LittleEndian::read_f32(&s[10..14]);
    let clutch = s[14];
    let gear = s[15] as i8;
    let engine_rpm = LittleEndian::read_u16(&s[16..18]);
    let drs = s[18];
    let rev_lights_pct = s[19];
    // bit value at 20..22 (ignored)

    // Map floats 0.0..1.0 to pct 0..100 (clamped)
    let throttle_pct = (throttle.clamp(0.0, 1.0) * 100.0).round() as u8;
    let brake_pct = (brake.clamp(0.0, 1.0) * 100.0).round() as u8;
    let steer_pct = (steer.clamp(-1.0, 1.0) * 100.0).round() as i8; // signed
    let _clutch_pct = clutch; // already 0..100, unused for now

    Some(CarTelemetrySummary { speed_kph, throttle_pct, steer_pct, brake_pct, gear, engine_rpm, drs, rev_lights_pct })
}

/// Extract track id from a Session packet (packet 1)
fn extract_track_id(buffer: &[u8], header: &F1Header) -> Option<i8> {
    if header.packet_id != 1 { return None; }
    let base = header.header_len;
    if buffer.len() < base + 8 { return None; }
    let track_id = buffer[base + 7] as i8; // per spec
    Some(track_id)
}

/// Extract player's current lap number from LapData packet (packet 2)
fn extract_player_lap(buffer: &[u8], header: &F1Header) -> Option<u8> {
    if header.packet_id != 2 { return None; }
    const LAP_DATA_SIZE: usize = 57; // calculated from spec
    let base = header.header_len;
    let idx = header.player_car_index as usize;
    let start = base + idx * LAP_DATA_SIZE;
    let needed = start + LAP_DATA_SIZE;
    if buffer.len() < needed { return None; }
    let current_lap_num = buffer[start + 33]; // offset to m_currentLapNum
    Some(current_lap_num)
}

/// Convert a byte slice to a lowercase hex string without separators
fn bytes_to_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for &b in data { out.push(HEX[(b >> 4) as usize] as char); out.push(HEX[(b & 0x0f) as usize] as char); }
    out
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let mut lap_logger = LapLogger::new(args.laps_out.clone());
    
    // Bind UDP socket
    let bind_addr = format!("{}:{}", args.iface, args.port);
    let socket = UdpSocket::bind(&bind_addr).await?;
    
    println!("🏎️  F1 Telemetry Logger started");
    println!("📡 Listening on {}", bind_addr);
    println!("⏹️  Press Ctrl+C to stop");
    println!();

    // Buffer for incoming packets
    let mut buffer = [0u8; 2048];

    // Setup graceful shutdown handler
    let shutdown = signal::ctrl_c();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            // Handle incoming UDP packets
            result = socket.recv_from(&mut buffer) => {
                match result {
                    Ok((len, src_addr)) => {
                        let timestamp = Utc::now();
                        let packet_data = &buffer[..len];
                        // Raw mode: do not attempt to parse header
                        let log_record = if args.raw {
                            LogRecord {
                                ts: timestamp,
                                src: src_addr.to_string(),
                                bytes: packet_data.len(),
                                parsed_header: false,
                                packet_format: None,
                                game_version: None,
                                packet_version: None,
                                packet_id: None,
                                packet_name: None,
                                session_uid: None,
                                session_time: None,
                                frame: None,
                                player_car_index: None,
                                note: None,
                                car_telemetry: None,
                                raw_hex: Some(bytes_to_hex(packet_data)),
                                overall_frame_identifier: None,
                            }
                        } else {
                            let record = create_log_record(packet_data, src_addr, timestamp);
                            // Optionally parse full body (framework)
                            if record.parsed_header { if let Ok(full_header) = parse_full_header(packet_data) { if let Ok(body) = parse_packet_body(&full_header, packet_data) { 
                                if lap_logger.enabled { // append to specific body file too
                                    if let Some(ref name) = record.packet_name { let _ = lap_logger.log_packet(&format!("{}Body", name), &serde_json::to_string(&body).unwrap()); }
                                }
                            } } }
                            // Lap tracking & per-lap logging (only if enabled and header parsed)
                            if lap_logger.enabled && record.parsed_header {
                                if let Some(pid) = record.packet_id { if let Some(ref name) = record.packet_name {
                                    // reuse header parsing by re-parsing minimal for track/lap
                                    if let Ok(header) = parse_f1_header(packet_data) {
                                        if let Some(track_id) = extract_track_id(packet_data, &header) { lap_logger.set_track_if_needed(track_id, timestamp); }
                                        if let Some(lap_num) = extract_player_lap(packet_data, &header) {
                                            let rotate = match lap_logger.current_lap { Some(cur) => lap_num > cur, None => lap_num > 0 };
                                            if rotate { let _ = lap_logger.rotate_lap(lap_num); }
                                        }
                                    }
                                    // Write packet JSON line if we have a lap directory
                                    let _ = lap_logger.log_packet(name, &serde_json::to_string(&record).unwrap());
                                } }
                            }
                            record
                        };
                        
                        // Apply packet filter if specified
                        if !args.raw { // filter only applies when we parsed headers
                            if let Some(filter_str) = &args.filter {
                            let allowed_ids: Vec<u8> = filter_str
                                .split(',')
                                .filter_map(|s| s.trim().parse().ok())
                                .collect();
                            
                                if let Some(packet_id) = log_record.packet_id {
                                    if !allowed_ids.contains(&packet_id) {
                                        continue; // Skip this packet
                                    }
                                } else if log_record.parsed_header {
                                    continue; // Skip if we can't determine packet ID
                                }
                            }
                        }
                        
                        // Output JSON
                        let json_output = if args.pretty {
                            serde_json::to_string_pretty(&log_record)?
                        } else {
                            serde_json::to_string(&log_record)?
                        };
                        
                        println!("{}", json_output);
                    }
                    Err(e) => {
                        eprintln!("❌ UDP receive error: {}", e);
                    }
                }
            }
            
            // Handle shutdown signal
            _ = &mut shutdown => {
                println!("\n🛑 Shutting down...");
                break;
            }
        }
    }

    Ok(())
}
