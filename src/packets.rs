use serde::{Serialize, Deserialize};
use byteorder::{ByteOrder, LittleEndian};

pub const NUM_CARS: usize = 22;
pub const NUM_MARSHAL_ZONES: usize = 21;
pub const NUM_WEATHER_SAMPLES: usize = 64;
pub const NUM_WEEKEND_SESSIONS: usize = 12;
pub const NUM_TYRE_STINTS: usize = 8;
pub const NUM_TYRE_SETS: usize = 20; // 13 slick + 7 wet
pub const NUM_LAPS_HISTORY: usize = 100;
pub const NUM_LAP_POSITIONS_HISTORY_LAPS: usize = 50;

#[derive(Debug, Serialize, Deserialize)]
pub struct PacketHeaderJSON {
    pub packet_format: u16,
    pub game_year: Option<u8>,
    pub game_major_version: u8,
    pub game_minor_version: u8,
    pub packet_version: u8,
    pub packet_id: u8,
    pub session_uid: u64,
    pub session_time: f32,
    pub frame_identifier: u32,
    pub overall_frame_identifier: Option<u32>,
    pub player_car_index: u8,
    pub secondary_player_car_index: u8,
}

#[derive(Debug)]
pub struct PacketHeaderRaw {
    pub packet_format: u16,
    pub game_year: Option<u8>,
    pub game_major_version: u8,
    pub game_minor_version: u8,
    pub packet_version: u8,
    pub packet_id: u8,
    pub session_uid: u64,
    pub session_time: f32,
    pub frame_identifier: u32,
    pub overall_frame_identifier: Option<u32>,
    pub player_car_index: u8,
    pub secondary_player_car_index: u8,
    pub header_len: usize,
}

impl From<&PacketHeaderRaw> for PacketHeaderJSON {
    fn from(h: &PacketHeaderRaw) -> Self {
        Self { packet_format: h.packet_format, game_year: h.game_year, game_major_version: h.game_major_version, game_minor_version: h.game_minor_version, packet_version: h.packet_version, packet_id: h.packet_id, session_uid: h.session_uid, session_time: h.session_time, frame_identifier: h.frame_identifier, overall_frame_identifier: h.overall_frame_identifier, player_car_index: h.player_car_index, secondary_player_car_index: h.secondary_player_car_index }
    }
}

pub fn parse_header(buffer: &[u8]) -> anyhow::Result<PacketHeaderRaw> {
    const LEGACY: usize = 24; const V2025: usize = 29;
    if buffer.len() < LEGACY { anyhow::bail!("buffer too small for header"); }
    let packet_format = LittleEndian::read_u16(&buffer[0..2]);
    if buffer.len() >= V2025 && packet_format >= 2025 {
        Ok(PacketHeaderRaw { packet_format, game_year: Some(buffer[2]), game_major_version: buffer[3], game_minor_version: buffer[4], packet_version: buffer[5], packet_id: buffer[6], session_uid: LittleEndian::read_u64(&buffer[7..15]), session_time: LittleEndian::read_f32(&buffer[15..19]), frame_identifier: LittleEndian::read_u32(&buffer[19..23]), overall_frame_identifier: Some(LittleEndian::read_u32(&buffer[23..27])), player_car_index: buffer[27], secondary_player_car_index: buffer[28], header_len: V2025 })
    } else {
        Ok(PacketHeaderRaw { packet_format, game_year: None, game_major_version: buffer[2], game_minor_version: buffer[3], packet_version: buffer[4], packet_id: buffer[5], session_uid: LittleEndian::read_u64(&buffer[6..14]), session_time: LittleEndian::read_f32(&buffer[14..18]), frame_identifier: LittleEndian::read_u32(&buffer[18..22]), overall_frame_identifier: None, player_car_index: buffer[22], secondary_player_car_index: buffer[23], header_len: LEGACY })
    }
}

// Utility reader
struct R<'a> { buf: &'a [u8], off: usize }
impl<'a> R<'a> {
    fn new(buf: &'a [u8], start: usize) -> Self { Self { buf, off: start } }
    fn ensure(&self, need: usize) -> anyhow::Result<()> { if self.off + need > self.buf.len() { anyhow::bail!("truncated packet body"); } Ok(()) }
    fn u8(&mut self) -> anyhow::Result<u8> { self.ensure(1)?; let v = self.buf[self.off]; self.off +=1; Ok(v) }
    fn i8(&mut self) -> anyhow::Result<i8> { Ok(self.u8()? as i8) }
    fn u16(&mut self) -> anyhow::Result<u16> { self.ensure(2)?; let v = LittleEndian::read_u16(&self.buf[self.off..self.off+2]); self.off+=2; Ok(v)}
    fn i16(&mut self) -> anyhow::Result<i16> { Ok(self.u16()? as i16) }
    fn u32(&mut self) -> anyhow::Result<u32> { self.ensure(4)?; let v = LittleEndian::read_u32(&self.buf[self.off..self.off+4]); self.off+=4; Ok(v)}
    fn f32(&mut self) -> anyhow::Result<f32> { self.ensure(4)?; let v = LittleEndian::read_f32(&self.buf[self.off..self.off+4]); self.off+=4; Ok(v)}
    fn f64(&mut self) -> anyhow::Result<f64> { self.ensure(8)?; let v = LittleEndian::read_f64(&self.buf[self.off..self.off+8]); self.off+=8; Ok(v)}
    fn bytes(&mut self, n: usize) -> anyhow::Result<&'a [u8]> { self.ensure(n)?; let s=&self.buf[self.off..self.off+n]; self.off+=n; Ok(s) }
}

// Due to size, we define only essential subsets for now; full fidelity can be expanded.

#[derive(Debug, Serialize, Deserialize)]
pub struct CarTelemetryDataJSON {
    pub speed: u16,
    pub throttle: f32,
    pub steer: f32,
    pub brake: f32,
    pub clutch: u8,
    pub gear: i8,
    pub engine_rpm: u16,
    pub drs: u8,
    pub rev_lights_percent: u8,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PacketCarTelemetryJSON { pub cars: Vec<CarTelemetryDataJSON>, pub mfd_panel_index: u8, pub mfd_panel_index_secondary: u8, pub suggested_gear: i8 }

pub fn parse_car_telemetry(header: &PacketHeaderRaw, buf: &[u8]) -> anyhow::Result<PacketCarTelemetryJSON> {
    let mut r = R::new(buf, header.header_len);
    let mut cars = Vec::with_capacity(NUM_CARS);
    for _ in 0..NUM_CARS { cars.push(CarTelemetryDataJSON{ speed: r.u16()?, throttle: r.f32()?, steer: r.f32()?, brake: r.f32()?, clutch: r.u8()?, gear: r.i8()?, engine_rpm: r.u16()?, drs: r.u8()?, rev_lights_percent: r.u8()?, }); r.u16()?; // revLightsBit
        // Skip arrays we don't yet expose (brake temps 4*2=8, tyres surface 4, inner 4, engine temp 2, tyre pressure 4*4=16, surface type 4)
        r.bytes(8+4+4+2+16+4)?; }
    let mfd = r.u8()?; let mfd2 = r.u8()?; let sg = r.i8()?; Ok(PacketCarTelemetryJSON { cars, mfd_panel_index: mfd, mfd_panel_index_secondary: mfd2, suggested_gear: sg })
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag="packet", rename_all="camelCase")]
pub enum PacketBody {
    CarTelemetry(PacketCarTelemetryJSON),
    TimeTrial(PacketTimeTrialJSON),
    Unsupported { id: u8, size: usize },
}

pub fn parse_body(header: &PacketHeaderRaw, buf: &[u8]) -> anyhow::Result<PacketBody> {
    match header.packet_id {
        6 => Ok(PacketBody::CarTelemetry(parse_car_telemetry(header, buf)?)),
        14 => Ok(PacketBody::TimeTrial(parse_time_trial(header, buf)?)),
        id => Ok(PacketBody::Unsupported { id, size: buf.len() }),
    }
}

// ---------------- Time Trial (packet 14) ----------------
#[derive(Debug, Serialize, Deserialize)]
pub struct TimeTrialDataSetJSON {
    pub car_idx: u8,
    pub team_id: u8,
    pub lap_time_ms: u32,
    pub sector1_time_ms: u32,
    pub sector2_time_ms: u32,
    pub sector3_time_ms: u32,
    pub traction_control: u8,
    pub gearbox_assist: u8,
    pub anti_lock_brakes: u8,
    pub equal_car_performance: u8,
    pub custom_setup: u8,
    pub valid: u8,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PacketTimeTrialJSON {
    pub player_session_best: TimeTrialDataSetJSON,
    pub personal_best: TimeTrialDataSetJSON,
    pub rival: TimeTrialDataSetJSON,
}

fn parse_time_trial(header: &PacketHeaderRaw, buf: &[u8]) -> anyhow::Result<PacketTimeTrialJSON> {
    let expected = header.header_len + 3*24; // 101 when header_len=29
    if buf.len() < expected { anyhow::bail!("TimeTrial packet truncated: have {} need {}", buf.len(), expected); }
    let mut r = R::new(buf, header.header_len);
    fn read_set(r: &mut R) -> anyhow::Result<TimeTrialDataSetJSON> {
        Ok(TimeTrialDataSetJSON { car_idx: r.u8()?, team_id: r.u8()?, lap_time_ms: r.u32()?, sector1_time_ms: r.u32()?, sector2_time_ms: r.u32()?, sector3_time_ms: r.u32()?, traction_control: r.u8()?, gearbox_assist: r.u8()?, anti_lock_brakes: r.u8()?, equal_car_performance: r.u8()?, custom_setup: r.u8()?, valid: r.u8()? })
    }
    let player_session_best = read_set(&mut r)?;
    let personal_best = read_set(&mut r)?;
    let rival = read_set(&mut r)?;
    Ok(PacketTimeTrialJSON { player_session_best, personal_best, rival })
}
