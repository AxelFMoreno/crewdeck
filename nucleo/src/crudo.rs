//! Lectura en crudo (modo blindado, DISENO §6.1): fanotify no ve las aperturas de dispositivos (el kernel no manda
//! eventos de permiso para ellos), así que root podría leer la bóveda, la base de datos o /etc/crewdeck con `debugfs`
//! o `dd` sobre el disco, la partición, el loop o el dm que los guardan (o un `mknod` propio del mismo dispositivo, o un
//! dm/loop nuevo encima). Con el LSM de BPF del kernel (Ubuntu lo trae activo: `bpf` en /sys/kernel/security/lsm) el
//! ayudante carga un programa pequeño en el gancho `file_open` que, **para cualquier ruta o nodo**, mira el dispositivo
//! (por su número, no por su nombre) y niega abrirlo a quien no sea:
//! - un proceso que descienda de una raíz verificada (el ayudante, el núcleo, systemd-udevd, smartd…; mismo pid y misma
//!   hora de inicio, así que un pid reciclado no vale), o
//! - una herramienta del sistema que necesita el disco pero no puede sacar archivos de él (blkid, grub-probe, lvm,
//!   smartctl, fsck…), por inodo de su ejecutable (y vigilada por si alguien la cambia).
//! Dispositivos: los que guardan Crewdeck (y el disco entero, y lo que se monte encima: dm, md, loop), sus nodos SCSI y
//! NVMe genéricos, `/dev/mem`, y **cualquier dispositivo de bloque nuevo** hasta que el ayudante lo clasifica (se
//! entera al momento por uevent): así un dm lineal recién creado sobre la partición no se puede leer ni un instante.
//! Además, en el gancho `locked_down`, niega a los demás lo que deja leer la memoria del kernel (/proc/kcore, /dev/mem,
//! leer memoria del kernel con BPF, kprobes, perf, kexec y módulos sin firmar), y en `bpf` que alguien suelte el
//! programa. Lo que se niega queda en un mapa que el ayudante lee y anota como aviso. Si el ayudante muere, el kernel
//! quita el programa (como fanotify): el guardia caído ya da su aviso.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

// =====================================================================================================================
// Llamadas al sistema
// =====================================================================================================================

extern "C" {
    fn syscall(n: i64, ...) -> i64;
    fn close(fd: i32) -> i32;
    fn socket(d: i32, t: i32, p: i32) -> i32;
    fn bind(fd: i32, a: *const u8, l: u32) -> i32;
    fn recv(fd: i32, b: *mut u8, n: usize, f: i32) -> isize;
}

#[cfg(target_arch = "x86_64")]
const SYS_BPF: i64 = 321;
#[cfg(target_arch = "aarch64")]
const SYS_BPF: i64 = 280;

const BPF_MAP_CREATE: i64 = 0;
const BPF_MAP_LOOKUP_ELEM: i64 = 1;
const BPF_MAP_UPDATE_ELEM: i64 = 2;
const BPF_MAP_DELETE_ELEM: i64 = 3;
const BPF_MAP_GET_NEXT_KEY: i64 = 4;
const BPF_PROG_LOAD: i64 = 5;
const BPF_LINK_CREATE: i64 = 28;
const BPF_MAP_TYPE_HASH: u32 = 1;
const BPF_MAP_TYPE_ARRAY: u32 = 2;
const BPF_PROG_TYPE_LSM: u32 = 29;
const BPF_LSM_MAC: u32 = 27;

fn bpf(cmd: i64, attr: &mut [u8]) -> Result<i64, i32> {
    let r = unsafe { syscall(SYS_BPF, cmd, attr.as_mut_ptr(), attr.len() as u32) };
    if r < 0 {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
    } else {
        Ok(r)
    }
}

fn pon32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_ne_bytes());
}

fn pon64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_ne_bytes());
}

fn crear_mapa(tipo: u32, clave: u32, valor: u32, max: u32, nombre: &str) -> Result<i32, String> {
    let mut a = [0u8; 128];
    pon32(&mut a, 0, tipo);
    pon32(&mut a, 4, clave);
    pon32(&mut a, 8, valor);
    pon32(&mut a, 12, max);
    // map_name está en el desplazamiento 28 (16 bytes).
    for (i, c) in nombre.bytes().take(15).enumerate() {
        a[28 + i] = c;
    }
    bpf(BPF_MAP_CREATE, &mut a).map(|f| f as i32).map_err(|e| format!("no se pudo crear el mapa {nombre} (error {e})"))
}

fn mapa_poner(fd: i32, k: &[u8], v: &[u8]) -> bool {
    let mut a = [0u8; 32];
    pon32(&mut a, 0, fd as u32);
    pon64(&mut a, 8, k.as_ptr() as u64);
    pon64(&mut a, 16, v.as_ptr() as u64);
    bpf(BPF_MAP_UPDATE_ELEM, &mut a).is_ok()
}

fn mapa_leer(fd: i32, k: &[u8], v: &mut [u8]) -> bool {
    let mut a = [0u8; 32];
    pon32(&mut a, 0, fd as u32);
    pon64(&mut a, 8, k.as_ptr() as u64);
    pon64(&mut a, 16, v.as_mut_ptr() as u64);
    bpf(BPF_MAP_LOOKUP_ELEM, &mut a).is_ok()
}

fn mapa_borrar(fd: i32, k: &[u8]) {
    let mut a = [0u8; 32];
    pon32(&mut a, 0, fd as u32);
    pon64(&mut a, 8, k.as_ptr() as u64);
    let _ = bpf(BPF_MAP_DELETE_ELEM, &mut a);
}

/// Todas las claves de un mapa (de `tam` bytes).
fn mapa_claves(fd: i32, tam: usize) -> Vec<Vec<u8>> {
    let mut v = vec![];
    let mut cur: Option<Vec<u8>> = None;
    for _ in 0..100_000 {
        let mut sig = vec![0u8; tam];
        let mut a = [0u8; 32];
        pon32(&mut a, 0, fd as u32);
        pon64(&mut a, 8, cur.as_ref().map(|c| c.as_ptr() as u64).unwrap_or(0));
        pon64(&mut a, 16, sig.as_mut_ptr() as u64);
        if bpf(BPF_MAP_GET_NEXT_KEY, &mut a).is_err() {
            break;
        }
        v.push(sig.clone());
        cur = Some(sig);
    }
    v
}

// =====================================================================================================================
// BTF del kernel (/sys/kernel/btf/vmlinux): ids de los ganchos y desplazamientos de los campos
// =====================================================================================================================

struct Btf {
    tipos: Vec<(u32, u32, u32, Vec<[u32; 3]>)>, // (name_off, info, size_or_type, miembros/valores)
    cadenas: Vec<u8>,
}

impl Btf {
    fn cargar() -> Result<Btf, String> {
        let b = std::fs::read("/sys/kernel/btf/vmlinux").map_err(|_| "el kernel no trae BTF (/sys/kernel/btf/vmlinux)".to_string())?;
        let u32_en = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        if b.len() < 24 || u16::from_le_bytes([b[0], b[1]]) != 0xeb9f {
            return Err("BTF no válido".into());
        }
        let hdr = u32_en(4) as usize;
        let (toff, tlen, soff, slen) = (u32_en(8) as usize, u32_en(12) as usize, u32_en(16) as usize, u32_en(20) as usize);
        let cadenas = b.get(hdr + soff..hdr + soff + slen).ok_or("BTF cortado")?.to_vec();
        let mut tipos = vec![(0, 0, 0, vec![])]; // el id 0 es «void»
        let mut o = hdr + toff;
        let fin = hdr + toff + tlen;
        while o + 12 <= fin {
            let (nombre, info, tam) = (u32_en(o), u32_en(o + 4), u32_en(o + 8));
            o += 12;
            let clase = (info >> 24) & 0x1f;
            let n = (info & 0xffff) as usize;
            let mut extra = vec![];
            match clase {
                1 | 14 | 17 => o += 4,
                3 => o += 12,
                4 | 5 | 15 | 19 => {
                    for _ in 0..n {
                        extra.push([u32_en(o), u32_en(o + 4), u32_en(o + 8)]);
                        o += 12;
                    }
                }
                6 | 13 => {
                    for _ in 0..n {
                        extra.push([u32_en(o), u32_en(o + 4), 0]);
                        o += 8;
                    }
                }
                _ => {}
            }
            tipos.push((nombre, info, tam, extra));
        }
        Ok(Btf { tipos, cadenas })
    }

    fn nombre(&self, off: u32) -> &str {
        let s = &self.cadenas[(off as usize).min(self.cadenas.len())..];
        std::str::from_utf8(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]).unwrap_or("")
    }

    fn clase(&self, id: u32) -> u32 {
        (self.tipos[id as usize].1 >> 24) & 0x1f
    }

    fn buscar(&self, clase: u32, nombre: &str) -> Option<u32> {
        (1..self.tipos.len() as u32).find(|&i| self.clase(i) == clase && self.nombre(self.tipos[i as usize].0) == nombre && (clase != 4 || self.tipos[i as usize].2 > 0))
    }

    /// Quita typedef, const, volatile, restrict y type_tag.
    fn real(&self, mut id: u32) -> u32 {
        for _ in 0..20 {
            match self.clase(id) {
                8 | 9 | 10 | 11 | 18 => id = self.tipos[id as usize].2,
                _ => break,
            }
        }
        id
    }

    /// Desplazamiento en bytes de un campo de una estructura (busca también dentro de las anónimas).
    fn campo(&self, estructura: &str, campo: &str) -> Result<u32, String> {
        let id = self.buscar(4, estructura).ok_or(format!("BTF sin struct {estructura}"))?;
        self.campo_en(id, campo).ok_or(format!("BTF sin {estructura}.{campo}"))
    }

    fn campo_en(&self, id: u32, campo: &str) -> Option<u32> {
        let (_, info, _, miembros) = &self.tipos[id as usize];
        let con_bits = info >> 31 == 1;
        for m in miembros {
            let bits = if con_bits { m[2] & 0xff_ffff } else { m[2] };
            if self.nombre(m[0]) == campo {
                return (bits % 8 == 0).then_some(bits / 8);
            }
            if m[0] == 0 {
                let t = self.real(m[1]);
                if matches!(self.clase(t), 4 | 5) {
                    if let Some(x) = self.campo_en(t, campo) {
                        return Some(bits / 8 + x);
                    }
                }
            }
        }
        None
    }

    fn valor_enum(&self, en: &str, nombre: &str) -> Option<u32> {
        let id = self.buscar(6, en)?;
        self.tipos[id as usize].3.iter().find(|v| self.nombre(v[0]) == nombre).map(|v| v[1])
    }
}

// =====================================================================================================================
// Ensamblador mínimo de BPF
// =====================================================================================================================

#[derive(Default)]
struct Asm {
    i: Vec<[u8; 8]>,
    saltos: Vec<(usize, String)>,
    etiquetas: HashMap<String, usize>,
}

const R0: u8 = 0;
const R1: u8 = 1;
const R2: u8 = 2;
const R3: u8 = 3;
const R4: u8 = 4;
const R6: u8 = 6;
const R7: u8 = 7;
const R8: u8 = 8;
const R9: u8 = 9;
const R10: u8 = 10;

impl Asm {
    fn ins(&mut self, code: u8, dst: u8, src: u8, off: i16, imm: i32) {
        let mut b = [0u8; 8];
        b[0] = code;
        b[1] = (src << 4) | dst;
        b[2..4].copy_from_slice(&off.to_le_bytes());
        b[4..8].copy_from_slice(&imm.to_le_bytes());
        self.i.push(b);
    }
    fn etiqueta(&mut self, e: &str) {
        self.etiquetas.insert(e.to_string(), self.i.len());
    }
    /// Salto condicional o incondicional a una etiqueta (se resuelve al final).
    fn salto(&mut self, code: u8, dst: u8, src: u8, imm: i32, e: &str) {
        self.saltos.push((self.i.len(), e.to_string()));
        self.ins(code, dst, src, 0, imm);
    }
    fn mov(&mut self, d: u8, imm: i32) {
        self.ins(0xb7, d, 0, 0, imm);
    }
    fn movr(&mut self, d: u8, s: u8) {
        self.ins(0xbf, d, s, 0, 0);
    }
    fn ld(&mut self, tam: u8, d: u8, s: u8, off: i16) {
        let c = match tam {
            8 => 0x79,
            4 => 0x61,
            2 => 0x69,
            _ => 0x71,
        };
        self.ins(c, d, s, off, 0);
    }
    fn st(&mut self, tam: u8, d: u8, off: i16, s: u8) {
        let c = match tam {
            8 => 0x7b,
            4 => 0x63,
            2 => 0x6b,
            _ => 0x73,
        };
        self.ins(c, d, s, off, 0);
    }
    fn mapa(&mut self, d: u8, fd: i32) {
        self.ins(0x18, d, 1, 0, fd);
        self.ins(0, 0, 0, 0, 0);
    }
    fn llamar(&mut self, f: i32) {
        self.ins(0x85, 0, 0, 0, f);
    }
    fn fin(mut self) -> Result<Vec<u8>, String> {
        for (p, e) in std::mem::take(&mut self.saltos) {
            let d = *self.etiquetas.get(&e).ok_or(format!("etiqueta {e}"))?;
            let off = d as i64 - p as i64 - 1;
            self.i[p][2..4].copy_from_slice(&(off as i16).to_le_bytes());
        }
        Ok(self.i.concat())
    }
}

const JEQ: u8 = 0x15;
const JNE: u8 = 0x55;
const JEQR: u8 = 0x1d;
const JNER: u8 = 0x5d;
const JA: u8 = 0x05;
const H_LOOKUP: i32 = 1;
const H_UPDATE: i32 = 2;
const H_PID_TGID: i32 = 14;
const H_UID_GID: i32 = 15;
const H_COMM: i32 = 16;
const H_TASK_BTF: i32 = 158;
const H_LEER: i32 = 113; // bpf_probe_read_kernel

struct Desp {
    f_inode: i16,
    i_mode: i16,
    i_rdev: i16,
    i_ino: i16,
    i_sb: i16,
    s_dev: i16,
    tgid: i16,
    real_parent: i16,
    group_leader: i16,
    mm: i16,
    inicio: i16,
    exe_file: i16,
    s_magic: i16,
    f_dentry: i16,
    d_nombre: i16,
    /// proc_inode.pid − proc_inode.vfs_inode (negativo: el inodo va dentro de proc_inode).
    proc_pid: i16,
    pid_tareas: i16,
    pid_enlaces: i16,
}

struct Mapas {
    disp: i32,
    mayores: i32,
    raices: i32,
    exes: i32,
    negados: i32,
    cuenta: i32,
    razones: i32,
    protegidos: i32,
    observadores: i32,
    exes_docker: i32,
}

/// ¿Algún antepasado (hasta 16) del proceso actual está en el mapa de raíces con su misma hora de inicio? Salta a
/// `si` en ese caso; si no, sigue. Deja la tarea en R8.
fn subir_raices(a: &mut Asm, d: &Desp, m: &Mapas, si: &str, pre: &str) {
    subir_en(a, d, m.raices, si, pre);
}

/// Igual, con otro mapa de pids raíz.
fn subir_en(a: &mut Asm, d: &Desp, mapa: i32, si: &str, pre: &str) {
    a.llamar(H_TASK_BTF);
    a.movr(R8, R0);
    a.movr(R9, R0);
    for k in 0..16 {
        let sig = format!("{pre}_s{k}");
        a.salto(JEQ, R9, 0, 0, &format!("{pre}_fuera"));
        // El hilo principal: la hora de inicio de un hilo no es la del proceso (y real_parent apunta a un hilo).
        a.ld(8, R9, R9, d.group_leader);
        a.salto(JEQ, R9, 0, 0, &format!("{pre}_fuera"));
        a.ld(4, R1, R9, d.tgid);
        a.salto(JEQ, R1, 0, 0, &format!("{pre}_fuera"));
        a.st(4, R10, -8, R1);
        a.mapa(R1, mapa);
        a.movr(R2, R10);
        a.ins(0x07, R2, 0, 0, -8);
        a.llamar(H_LOOKUP);
        a.salto(JEQ, R0, 0, 0, &sig);
        a.ld(8, R1, R0, 0);
        a.ld(8, R2, R9, d.inicio);
        a.ins(0x37, R2, 0, 0, 10_000_000); // ns → ticks (USER_HZ = 100), como /proc/<pid>/stat
        a.salto(JEQR, R1, R2, 0, si);
        a.etiqueta(&sig);
        a.ld(4, R1, R9, d.tgid);
        a.salto(JEQ, R1, 0, 1, &format!("{pre}_fuera"));
        a.ld(8, R9, R9, d.real_parent);
    }
    a.etiqueta(&format!("{pre}_fuera"));
}

/// ¿El ejecutable de la tarea en R8 está en el mapa `mapa` (inodo y dispositivo)? Salta a `si`; si no, a `no`.
fn exe_en(a: &mut Asm, d: &Desp, mapa: i32, si: &str, no: &str) {
    a.ld(8, R1, R8, d.mm);
    a.salto(JEQ, R1, 0, 0, no);
    a.ld(8, R1, R1, d.exe_file);
    a.salto(JEQ, R1, 0, 0, no);
    a.ld(8, R1, R1, d.f_inode);
    a.salto(JEQ, R1, 0, 0, no);
    a.ld(8, R2, R1, d.i_ino);
    a.st(8, R10, -64, R2);
    a.ld(8, R3, R1, d.i_sb);
    a.salto(JEQ, R3, 0, 0, no);
    a.ld(4, R3, R3, d.s_dev);
    a.st(8, R10, -56, R3);
    a.mapa(R1, mapa);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -64);
    a.llamar(H_LOOKUP);
    a.salto(JNE, R0, 0, 0, si);
    a.salto(JA, 0, 0, 0, no);
}

/// Anota lo negado (clave = dispositivo o motivo, en R7) y devuelve -EPERM.
fn negar(a: &mut Asm, m: &Mapas) {
    a.st(8, R10, -48, R7);
    a.llamar(H_UID_GID);
    a.st(4, R10, -40, R0);
    a.mov(R1, 0);
    a.st(4, R10, -36, R1);
    a.movr(R1, R10);
    a.ins(0x07, R1, 0, 0, -32);
    a.mov(R2, 16);
    a.llamar(H_COMM);
    a.llamar(H_PID_TGID);
    a.ins(0x77, R0, 0, 0, 32);
    a.st(4, R10, -52, R0);
    a.mapa(R1, m.negados);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -52);
    a.movr(R3, R10);
    a.ins(0x07, R3, 0, 0, -48);
    a.mov(R4, 0);
    a.llamar(H_UPDATE);
    a.mov(R0, -1);
    a.ins(0x95, 0, 0, 0, 0);
}

/// ¿Quien mira puede ver un proceso protegido? systemd (pid 1), el diario, Crewdeck y sus hijos, otro proceso
/// protegido o un programa de Docker (por inodo). Salta a `si`; si no, sigue (a negar).
fn puede_mirar(a: &mut Asm, d: &Desp, m: &Mapas, si: &str, pre: &str) {
    a.llamar(H_PID_TGID);
    a.ins(0x77, R0, 0, 0, 32);
    a.st(4, R10, -8, R0);
    a.mapa(R1, m.observadores);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -8);
    a.llamar(H_LOOKUP);
    a.salto(JNE, R0, 0, 0, si);
    subir_raices(a, d, m, si, &format!("{pre}r"));
    subir_en(a, d, m.protegidos, si, &format!("{pre}p"));
    let no = format!("{pre}_no");
    exe_en(a, d, m.exes_docker, si, &no);
    a.etiqueta(&no);
}

/// Lee `tam` bytes de la dirección del kernel en R3 a la pila (R10+`pila`). Si falla, salta a `mal`.
fn leer_kernel(a: &mut Asm, pila: i16, tam: i32, mal: &str) {
    a.movr(R1, R10);
    a.ins(0x07, R1, 0, 0, pila as i32);
    a.mov(R2, tam);
    a.llamar(H_LEER);
    a.salto(JNE, R0, 0, 0, mal);
}

/// /proc/<pid>/environ de un proceso protegido (o de un hijo suyo): en este kernel abrirlo no pasa por la
/// comprobación de ptrace que respeta el LSM, así que se niega al abrir el archivo. R6 = contexto.
fn proc_environ(a: &mut Asm, d: &Desp, m: &Mapas) {
    a.ld(8, R2, R6, 0);
    a.salto(JEQ, R2, 0, 0, "no_proc");
    a.ld(8, R3, R2, d.f_inode);
    a.salto(JEQ, R3, 0, 0, "no_proc");
    a.ld(8, R4, R3, d.i_sb);
    a.salto(JEQ, R4, 0, 0, "no_proc");
    a.ld(8, R4, R4, d.s_magic);
    a.salto(JNE, R4, 0, 0x9fa0, "no_proc");
    // Nombre: "environ\0" (8 bytes).
    a.ld(8, R3, R2, d.f_dentry);
    a.salto(JEQ, R3, 0, 0, "no_proc");
    a.ld(8, R3, R3, d.d_nombre);
    a.salto(JEQ, R3, 0, 0, "no_proc");
    leer_kernel(a, -40, 8, "no_proc");
    a.ld(8, R1, R10, -40);
    a.ins(0x18, R2, 0, 0, 0x6976_6e65);
    a.ins(0, 0, 0, 0, 0x006e_6f72);
    a.salto(JNER, R1, R2, 0, "no_proc");
    // De quién es: proc_inode.pid → primera tarea → sus antepasados.
    a.ld(8, R2, R6, 0);
    a.ld(8, R3, R2, d.f_inode);
    a.ins(0x07, R3, 0, 0, d.proc_pid as i32);
    leer_kernel(a, -40, 8, "no_proc");
    a.ld(8, R3, R10, -40);
    a.salto(JEQ, R3, 0, 0, "no_proc");
    a.ins(0x07, R3, 0, 0, d.pid_tareas as i32);
    leer_kernel(a, -40, 8, "no_proc");
    a.ld(8, R9, R10, -40);
    a.salto(JEQ, R9, 0, 0, "no_proc");
    a.ins(0x17, R9, 0, 0, d.pid_enlaces as i32);
    for k in 0..16 {
        let sig = format!("en_s{k}");
        a.salto(JEQ, R9, 0, 0, "no_proc");
        a.movr(R3, R9);
        a.ins(0x07, R3, 0, 0, d.group_leader as i32);
        leer_kernel(a, -40, 8, "no_proc");
        a.ld(8, R9, R10, -40);
        a.salto(JEQ, R9, 0, 0, "no_proc");
        a.movr(R3, R9);
        a.ins(0x07, R3, 0, 0, d.tgid as i32);
        leer_kernel(a, -8, 4, "no_proc");
        a.ld(4, R7, R10, -8);
        a.salto(JEQ, R7, 0, 0, "no_proc");
        a.mapa(R1, m.protegidos);
        a.movr(R2, R10);
        a.ins(0x07, R2, 0, 0, -8);
        a.llamar(H_LOOKUP);
        a.salto(JEQ, R0, 0, 0, &sig);
        a.ld(8, R1, R0, 0);
        a.st(8, R10, -64, R1);
        a.movr(R3, R9);
        a.ins(0x07, R3, 0, 0, d.inicio as i32);
        leer_kernel(a, -40, 8, "no_proc");
        a.ld(8, R2, R10, -40);
        a.ins(0x37, R2, 0, 0, 10_000_000);
        a.ld(8, R1, R10, -64);
        a.salto(JEQR, R1, R2, 0, "env_prot");
        a.etiqueta(&sig);
        a.salto(JEQ, R7, 0, 1, "no_proc");
        a.movr(R3, R9);
        a.ins(0x07, R3, 0, 0, d.real_parent as i32);
        leer_kernel(a, -40, 8, "no_proc");
        a.ld(8, R9, R10, -40);
    }
    a.salto(JA, 0, 0, 0, "no_proc");
    a.etiqueta("env_prot");
    puede_mirar(a, d, m, "dejar", "em");
    a.mov(R1, 5);
    a.ins(0x67, R1, 0, 0, 32);
    a.ins(0x4f, R7, R1, 0, 0);
    negar(a, m);
    a.etiqueta("no_proc");
}

fn programa_abrir(d: &Desp, m: &Mapas) -> Result<Vec<u8>, String> {
    let mut a = Asm::default();
    a.movr(R6, R1);
    // Contador: el ayudante comprueba que el programa sigue puesto (cada apertura lo sube).
    a.mov(R1, 0);
    a.st(4, R10, -4, R1);
    a.mapa(R1, m.cuenta);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -4);
    a.llamar(H_LOOKUP);
    a.salto(JEQ, R0, 0, 0, "sin_cuenta");
    a.mov(R1, 1);
    a.ins(0xdb, R0, R1, 0, 0); // atomic add
    a.etiqueta("sin_cuenta");
    proc_environ(&mut a, d, m);
    a.ld(8, R2, R6, 0);
    a.salto(JEQ, R2, 0, 0, "dejar");
    a.ld(8, R3, R2, d.f_inode);
    a.salto(JEQ, R3, 0, 0, "dejar");
    a.ld(2, R4, R3, d.i_mode);
    a.ins(0x57, R4, 0, 0, 0xf000);
    a.ld(4, R7, R3, d.i_rdev);
    a.salto(JEQ, R4, 0, 0x6000, "bloque");
    a.salto(JNE, R4, 0, 0x2000, "dejar");
    // Carácter: solo los que están en el mapa (o de un mayor de riesgo: SCSI/NVMe genéricos).
    a.movr(R9, R7);
    a.mov(R1, 2);
    a.ins(0x67, R1, 0, 0, 32);
    a.ins(0x4f, R7, R1, 0, 0);
    a.st(8, R10, -16, R7);
    a.mapa(R1, m.disp);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -16);
    a.llamar(H_LOOKUP);
    a.salto(JEQ, R0, 0, 0, "car_desconocido");
    a.ld(4, R1, R0, 0);
    a.salto(JEQ, R1, 0, 2, "dejar");
    a.salto(JA, 0, 0, 0, "mirar");
    a.etiqueta("car_desconocido");
    a.ins(0x77, R9, 0, 0, 20);
    a.st(4, R10, -20, R9);
    a.mapa(R1, m.mayores);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -20);
    a.llamar(H_LOOKUP);
    a.salto(JEQ, R0, 0, 0, "dejar");
    a.salto(JA, 0, 0, 0, "mirar");
    // Bloque: los clasificados como seguros pasan; los de Crewdeck y los que aún no se conocen, solo a quien toca.
    a.etiqueta("bloque");
    a.mov(R1, 1);
    a.ins(0x67, R1, 0, 0, 32);
    a.ins(0x4f, R7, R1, 0, 0);
    a.st(8, R10, -16, R7);
    a.mapa(R1, m.disp);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -16);
    a.llamar(H_LOOKUP);
    a.salto(JEQ, R0, 0, 0, "mirar");
    a.ld(4, R1, R0, 0);
    a.salto(JEQ, R1, 0, 2, "dejar");
    a.etiqueta("mirar");
    subir_raices(&mut a, d, m, "dejar", "ab");
    // ¿Herramienta del sistema permitida? (inodo y dispositivo de su ejecutable)
    exe_en(&mut a, d, m.exes, "dejar", "negar");
    a.etiqueta("negar");
    negar(&mut a, m);
    a.etiqueta("dejar");
    a.mov(R0, 0);
    a.ins(0x95, 0, 0, 0, 0);
    a.fin()
}

/// `locked_down(reason)`: lo de la lista solo para quien desciende de una raíz verificada.
fn programa_kernel(d: &Desp, m: &Mapas) -> Result<Vec<u8>, String> {
    let mut a = Asm::default();
    a.ld(8, R7, R1, 0);
    a.ins(0x57, R7, 0, 0, 0xffff);
    a.st(4, R10, -4, R7);
    a.mapa(R1, m.razones);
    a.movr(R2, R10);
    a.ins(0x07, R2, 0, 0, -4);
    a.llamar(H_LOOKUP);
    a.salto(JEQ, R0, 0, 0, "dejar");
    a.mov(R1, 3);
    a.ins(0x67, R1, 0, 0, 32);
    a.ins(0x4f, R7, R1, 0, 0);
    subir_raices(&mut a, d, m, "dejar", "lk");
    negar(&mut a, m);
    a.etiqueta("dejar");
    a.mov(R0, 0);
    a.ins(0x95, 0, 0, 0, 0);
    a.fin()
}

/// `bpf(cmd, …)`: soltar un enlace de BPF (BPF_LINK_DETACH) solo para quien desciende de una raíz verificada.
fn programa_bpf(d: &Desp, m: &Mapas) -> Result<Vec<u8>, String> {
    let mut a = Asm::default();
    a.ld(8, R7, R1, 0);
    a.ins(0x67, R7, 0, 0, 32);
    a.ins(0x77, R7, 0, 0, 32);
    a.salto(JNE, R7, 0, 34, "dejar");
    a.mov(R1, 4);
    a.ins(0x67, R1, 0, 0, 32);
    a.ins(0x4f, R7, R1, 0, 0);
    subir_raices(&mut a, d, m, "dejar", "bp");
    negar(&mut a, m);
    a.etiqueta("dejar");
    a.mov(R0, 0);
    a.ins(0x95, 0, 0, 0, 0);
    a.fin()
}

/// `ptrace_access_check(child, mode)`: leer /proc/<pid>/environ, mem, fd, cmdline de un proceso protegido (Crewdeck,
/// sus hijos —git con el token, restic— y los procesos de los agentes) solo para Crewdeck, systemd, el diario y los
/// programas de Docker (por inodo). Así root no saca tokens ni claves del entorno de nadie de Crewdeck.
fn programa_ptrace(d: &Desp, m: &Mapas) -> Result<Vec<u8>, String> {
    let mut a = Asm::default();
    a.movr(R6, R1);
    a.ld(8, R1, R6, 8);
    a.st(8, R10, -72, R1);
    a.ld(8, R9, R6, 0);
    a.salto(JEQ, R9, 0, 0, "dejar");
    a.ld(4, R7, R9, d.tgid);
    // ¿El proceso al que se mira es (o desciende de) uno protegido?
    for k in 0..16 {
        let sig = format!("pt_s{k}");
        a.salto(JEQ, R9, 0, 0, "dejar");
        a.ld(8, R9, R9, d.group_leader);
        a.salto(JEQ, R9, 0, 0, "dejar");
        a.ld(4, R1, R9, d.tgid);
        a.salto(JEQ, R1, 0, 0, "dejar");
        a.st(4, R10, -8, R1);
        a.mapa(R1, m.protegidos);
        a.movr(R2, R10);
        a.ins(0x07, R2, 0, 0, -8);
        a.llamar(H_LOOKUP);
        a.salto(JEQ, R0, 0, 0, &sig);
        a.ld(8, R1, R0, 0);
        a.ld(8, R2, R9, d.inicio);
        a.ins(0x37, R2, 0, 0, 10_000_000);
        a.salto(JEQR, R1, R2, 0, "protegido");
        a.etiqueta(&sig);
        a.ld(4, R1, R9, d.tgid);
        a.salto(JEQ, R1, 0, 1, "dejar");
        a.ld(8, R9, R9, d.real_parent);
    }
    a.salto(JA, 0, 0, 0, "dejar");
    a.etiqueta("protegido");
    // Quien mira: systemd, el diario (solo ese proceso), Crewdeck (y sus hijos), otro protegido o Docker.
    puede_mirar(&mut a, d, m, "dejar", "pm");
    a.mov(R1, 5);
    a.ins(0x67, R1, 0, 0, 32);
    a.ins(0x4f, R7, R1, 0, 0);
    // Las consultas «sin auditar» (ps leyendo wchan…) se niegan sin aviso.
    a.ld(8, R1, R10, -72);
    a.ins(0x57, R1, 0, 0, 4);
    a.salto(JNE, R1, 0, 0, "callado");
    negar(&mut a, m);
    a.etiqueta("callado");
    a.mov(R0, -1);
    a.ins(0x95, 0, 0, 0, 0);
    a.etiqueta("dejar");
    a.mov(R0, 0);
    a.ins(0x95, 0, 0, 0, 0);
    a.fin()
}

fn cargar_programa(codigo: &[u8], btf_id: u32, nombre: &str) -> Result<i32, String> {
    // Primero sin registro (un registro largo llenaría el búfer y fallaría); si el kernel no lo acepta, con registro.
    cargar_con(codigo, btf_id, nombre, 0).or_else(|e0| cargar_con(codigo, btf_id, nombre, 1).map_err(|e1| format!("{e0} · {e1}")))
}

fn cargar_con(codigo: &[u8], btf_id: u32, nombre: &str, nivel: u32) -> Result<i32, String> {
    let lic = b"GPL\0";
    let mut log = vec![0u8; if nivel == 0 { 0 } else { 16 << 20 }];
    let mut a = [0u8; 160];
    pon32(&mut a, 0, BPF_PROG_TYPE_LSM);
    pon32(&mut a, 4, (codigo.len() / 8) as u32);
    pon64(&mut a, 8, codigo.as_ptr() as u64);
    pon64(&mut a, 16, lic.as_ptr() as u64);
    pon32(&mut a, 24, nivel); // log_level
    if nivel > 0 {
        pon32(&mut a, 28, log.len() as u32);
        pon64(&mut a, 32, log.as_mut_ptr() as u64);
    }
    for (i, c) in nombre.bytes().take(15).enumerate() {
        a[48 + i] = c; // prog_name
    }
    pon32(&mut a, 68, BPF_LSM_MAC); // expected_attach_type
    pon32(&mut a, 108, btf_id); // attach_btf_id
    match bpf(BPF_PROG_LOAD, &mut a) {
        Ok(fd) => Ok(fd as i32),
        Err(e) => {
            let l = String::from_utf8_lossy(&log[..log.iter().position(|c| *c == 0).unwrap_or(0)]).to_string();
            let fin: String = l.lines().filter(|x| !x.starts_with("processed ") && !x.starts_with("verification time")).rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
            Err(format!("el kernel no aceptó el programa {nombre} (error {e}): {fin}"))
        }
    }
}

fn enganchar(prog: i32) -> Result<i32, String> {
    let mut a = [0u8; 64];
    pon32(&mut a, 0, prog as u32);
    pon32(&mut a, 4, 0);
    pon32(&mut a, 8, BPF_LSM_MAC);
    bpf(BPF_LINK_CREATE, &mut a).map(|f| f as i32).map_err(|e| format!("no se pudo enganchar (error {e})"))
}

// =====================================================================================================================
// Estado y mantenimiento
// =====================================================================================================================

struct Cargado {
    mapas: Mapas,
    fds: Vec<i32>,
    cuenta_antes: u64,
    sin_cambio: u32,
    partes: Vec<String>,
}

static CARGADO: Mutex<Option<Cargado>> = Mutex::new(None);
static MOTIVO: Mutex<String> = Mutex::new(String::new());
static ESCUCHA: AtomicBool = AtomicBool::new(false);
static PEDIDO: AtomicBool = AtomicBool::new(false);
static PROTEGIDOS: AtomicU64 = AtomicU64::new(0);

/// Herramientas que leen discos en crudo para lo suyo pero no sacan archivos (y las de udev/SMART). Por inodo.
pub const HERRAMIENTAS: [&str; 33] = [
    "/usr/sbin/blkid", "/usr/bin/udevadm", "/usr/lib/systemd/systemd-udevd", "/usr/sbin/smartctl", "/usr/sbin/smartd", "/usr/sbin/grub-probe",
    "/usr/sbin/grub-install", "/usr/sbin/grub-bios-setup", "/usr/lib/grub/i386-pc/grub-bios-setup", "/usr/sbin/lvm", "/usr/sbin/dmsetup", "/usr/sbin/cryptsetup",
    "/usr/sbin/mdadm", "/usr/sbin/partprobe", "/usr/sbin/parted", "/usr/sbin/sfdisk", "/usr/sbin/fdisk", "/usr/sbin/sgdisk", "/usr/sbin/e2fsck",
    "/usr/sbin/fsck", "/usr/sbin/fsck.ext4", "/usr/sbin/fsck.vfat", "/usr/sbin/fsck.fat", "/usr/sbin/resize2fs", "/usr/sbin/tune2fs", "/usr/sbin/dumpe2fs",
    "/usr/sbin/mkfs.ext4", "/usr/sbin/mke2fs", "/usr/sbin/wipefs", "/usr/sbin/hdparm", "/usr/sbin/nvme", "/usr/sbin/multipathd", "/usr/sbin/btrfs",
];
/// Programas de Docker que entran en los procesos de los contenedores (exec, inspección).
const DOCKER_EXES: [&str; 7] = ["/usr/bin/dockerd", "/usr/bin/containerd", "/usr/bin/containerd-shim-runc-v2", "/usr/bin/runc", "/usr/sbin/runc", "/usr/bin/docker-init", "/usr/libexec/docker/docker-init"];

fn poner_exes(mapa: i32, rutas: &[&str]) {
    let mut exes = HashSet::new();
    for h in rutas {
        if let Ok(x) = std::fs::metadata(h) {
            let mut k = [0u8; 16];
            k[..8].copy_from_slice(&x.ino().to_ne_bytes());
            k[8..].copy_from_slice(&(kdev_de_st(x.dev()) as u64).to_ne_bytes());
            exes.insert(k.to_vec());
            mapa_poner(mapa, &k, &1u32.to_ne_bytes());
        }
    }
    for k in mapa_claves(mapa, 16) {
        if !exes.contains(&k) {
            mapa_borrar(mapa, &k);
        }
    }
}

/// Servicios cuyo proceso principal (y sus hijos) pueden abrir discos: udev, SMART y multipath.
const SERVICIOS: [&str; 4] = ["systemd-udevd.service", "smartmontools.service", "smartd.service", "multipathd.service"];
/// Motivos de `locked_down` que se niegan a los demás: leer la memoria del kernel o meterle código.
const RAZONES: [&str; 9] = ["LOCKDOWN_DEV_MEM", "LOCKDOWN_KCORE", "LOCKDOWN_BPF_READ_KERNEL", "LOCKDOWN_KPROBES", "LOCKDOWN_PERF", "LOCKDOWN_KEXEC", "LOCKDOWN_MODULE_SIGNATURE", "LOCKDOWN_MMIOTRACE", "LOCKDOWN_IOPORT"];

pub fn disponible() -> Result<(), String> {
    let l = std::fs::read_to_string("/sys/kernel/security/lsm").unwrap_or_default();
    if !l.split(',').any(|x| x.trim() == "bpf") {
        return Err("el kernel no tiene activo el LSM de BPF (falta «bpf» en lsm=): la lectura en crudo del disco no se puede impedir".into());
    }
    if !Path::new("/sys/kernel/btf/vmlinux").exists() {
        return Err("el kernel no trae BTF: la lectura en crudo del disco no se puede impedir".into());
    }
    Ok(())
}

/// Carga y engancha los programas (al encender el blindado). Error: no hay protección frente a la lectura en crudo.
pub fn encender() -> Result<(), String> {
    let mut g = CARGADO.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_some() {
        return Ok(());
    }
    let r = (|| -> Result<Cargado, String> {
        disponible()?;
        let btf = Btf::cargar()?;
        let c = |s: &str, f: &str| btf.campo(s, f).map(|x| x as i16);
        let d = Desp {
            f_inode: c("file", "f_inode")?,
            i_mode: c("inode", "i_mode")?,
            i_rdev: c("inode", "i_rdev")?,
            i_ino: c("inode", "i_ino")?,
            i_sb: c("inode", "i_sb")?,
            s_dev: c("super_block", "s_dev")?,
            tgid: c("task_struct", "tgid")?,
            real_parent: c("task_struct", "real_parent")?,
            group_leader: c("task_struct", "group_leader")?,
            mm: c("task_struct", "mm")?,
            inicio: c("task_struct", "start_boottime")?,
            exe_file: c("mm_struct", "exe_file")?,
            s_magic: c("super_block", "s_magic")?,
            f_dentry: c("file", "f_path")? + c("path", "dentry")?,
            d_nombre: c("dentry", "d_name")? + c("qstr", "name")?,
            proc_pid: c("proc_inode", "pid")? - c("proc_inode", "vfs_inode")?,
            pid_tareas: c("pid", "tasks")?,
            pid_enlaces: c("task_struct", "pid_links")?,
        };
        let mut fds = vec![];
        let mut mapa = |t, k, v, n, nom| -> Result<i32, String> {
            let f = crear_mapa(t, k, v, n, nom)?;
            fds.push(f);
            Ok(f)
        };
        let m = Mapas {
            disp: mapa(BPF_MAP_TYPE_HASH, 8, 4, 8192, "cd_disp")?,
            mayores: mapa(BPF_MAP_TYPE_HASH, 4, 4, 64, "cd_mayores")?,
            raices: mapa(BPF_MAP_TYPE_HASH, 4, 8, 1024, "cd_raices")?,
            exes: mapa(BPF_MAP_TYPE_HASH, 16, 4, 256, "cd_exes")?,
            negados: mapa(BPF_MAP_TYPE_HASH, 4, 32, 1024, "cd_negados")?,
            cuenta: mapa(BPF_MAP_TYPE_ARRAY, 4, 8, 1, "cd_cuenta")?,
            razones: mapa(BPF_MAP_TYPE_HASH, 4, 4, 64, "cd_razones")?,
            protegidos: mapa(BPF_MAP_TYPE_HASH, 4, 8, 4096, "cd_protegidos")?,
            observadores: mapa(BPF_MAP_TYPE_HASH, 4, 4, 64, "cd_observa")?,
            exes_docker: mapa(BPF_MAP_TYPE_HASH, 16, 4, 64, "cd_exes_dock")?,
        };
        for r in RAZONES {
            if let Some(v) = btf.valor_enum("lockdown_reason", r) {
                mapa_poner(m.razones, &v.to_ne_bytes(), &1u32.to_ne_bytes());
            }
        }
        // Antes de enganchar: lo que hay que proteger y quién puede (si no, el primer instante lo negaría todo).
        llenar(&m);
        let mut partes = vec![];
        let ganchos: [(&str, &str, fn(&Desp, &Mapas) -> Result<Vec<u8>, String>, bool); 4] = [
            ("bpf_lsm_file_open", "cd_abrir", programa_abrir, true),
            ("bpf_lsm_ptrace_access_check", "cd_ptrace", programa_ptrace, false),
            ("bpf_lsm_locked_down", "cd_kernel", programa_kernel, false),
            ("bpf_lsm_bpf", "cd_bpf", programa_bpf, false),
        ];
        for (gancho, nombre, prog, obligatorio) in ganchos {
            let r = (|| {
                let id = btf.buscar(12, gancho).ok_or(format!("el kernel no tiene el gancho {gancho}"))?;
                let p = cargar_programa(&prog(&d, &m)?, id, nombre)?;
                fds.push(p);
                let l = enganchar(p)?;
                fds.push(l);
                Ok::<(), String>(())
            })();
            match r {
                Ok(()) => partes.push(nombre.to_string()),
                Err(e) if obligatorio => {
                    for f in &fds {
                        unsafe { close(*f) };
                    }
                    return Err(e);
                }
                Err(e) => eprintln!("Guardia (crudo): {e}"),
            }
        }
        Ok(Cargado { mapas: m, fds, cuenta_antes: 0, sin_cambio: 0, partes })
    })();
    match r {
        Ok(c) => {
            *g = Some(c);
            *MOTIVO.lock().unwrap_or_else(|e| e.into_inner()) = String::new();
            drop(g);
            escuchar_uevents();
            Ok(())
        }
        Err(e) => {
            *MOTIVO.lock().unwrap_or_else(|e| e.into_inner()) = e.clone();
            Err(e)
        }
    }
}

/// Al desactivar el blindado: se sueltan los programas (cerrar los descriptores los quita).
pub fn apagar() {
    if let Some(c) = CARGADO.lock().unwrap_or_else(|e| e.into_inner()).take() {
        for f in c.fds.iter().rev() {
            unsafe { close(*f) };
        }
    }
}

pub fn estado() -> Value {
    let g = CARGADO.lock().unwrap_or_else(|e| e.into_inner());
    json!({
        "activo": g.is_some(),
        "partes": g.as_ref().map(|c| c.partes.clone()).unwrap_or_default(),
        "protegidos": PROTEGIDOS.load(Ordering::Relaxed),
        "motivo": Some(MOTIVO.lock().unwrap_or_else(|e| e.into_inner()).clone()).filter(|m| !m.is_empty()),
    })
}

/// Número de dispositivo del kernel (major << 20 | minor) a partir de «M:m».
fn kdev(mm: &str) -> Option<u32> {
    let (a, b) = mm.trim().split_once(':')?;
    let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
    (a < 4096 && b < (1 << 20)).then_some((a << 20) | b)
}

/// st_dev (formato de usuario) → número del kernel.
fn kdev_de_st(d: u64) -> u32 {
    let mayor = ((d >> 8) & 0xfff) | ((d >> 32) & !0xfff);
    let menor = (d & 0xff) | ((d >> 12) & !0xff);
    ((mayor as u32) << 20) | (menor as u32 & 0xf_ffff)
}

/// Dispositivo que hay debajo de una ruta (según el montaje que la contiene): el «M:m» de mountinfo, o el de la fuente
/// si es un número anónimo (btrfs).
fn dispositivo_de(ruta: &Path) -> Option<u32> {
    let real = std::fs::canonicalize(ruta).ok()?;
    let mi = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    let mut mejor: Option<(usize, u32)> = None;
    for l in mi.lines() {
        let c: Vec<&str> = l.split(' ').collect();
        let Some(punto) = c.get(4).map(|p| p.replace("\\040", " ")) else { continue };
        if !(real == Path::new(&punto) || real.starts_with(&punto)) {
            continue;
        }
        let sep = c.iter().position(|x| *x == "-").unwrap_or(c.len());
        let fuente = c.get(sep + 2).copied().unwrap_or("");
        let mut dev = c.get(2).and_then(|x| kdev(x));
        if dev.is_some_and(|d| d >> 20 == 0) {
            dev = std::fs::metadata(fuente).ok().filter(|m| m.rdev() != 0).map(|m| kdev_de_st(m.rdev()));
        }
        if let Some(d) = dev {
            if mejor.is_none_or(|(n, _)| punto.len() >= n) {
                mejor = Some((punto.len(), d));
            }
        }
    }
    mejor.map(|(_, d)| d)
}

/// Los dispositivos de bloque del sistema: nombre → número; y cuáles hay que proteger.
fn clasificar() -> (HashMap<String, u32>, HashSet<u32>) {
    let mut todos = HashMap::new();
    for x in std::fs::read_dir("/sys/class/block").into_iter().flatten().flatten() {
        if let Some(d) = std::fs::read_to_string(x.path().join("dev")).ok().and_then(|s| kdev(&s)) {
            todos.insert(x.file_name().to_string_lossy().to_string(), d);
        }
    }
    let mut prot: HashSet<u32> = HashSet::new();
    let datos = crate::boveda::datos();
    for p in [PathBuf::from("/etc/crewdeck"), datos.clone(), crate::boveda::punto(), PathBuf::from("/var/lib/crewdeck-guardia"), PathBuf::from("/var/lib/crewdeck-boveda"), PathBuf::from("/run/crewdeck-guardia")] {
        if let Some(d) = dispositivo_de(&p).filter(|d| d >> 20 != 0) {
            prot.insert(d);
        }
    }
    // Hasta que no cambie: el disco entero de una partición protegida, lo que va encima (dm, md: «slaves») y los loop
    // sobre un dispositivo protegido o sobre la imagen de la bóveda.
    for _ in 0..10 {
        let antes = prot.len();
        for (n, d) in &todos {
            let base = Path::new("/sys/class/block").join(n);
            let mut si = false;
            for x in std::fs::read_dir(base.join("slaves")).into_iter().flatten().flatten() {
                si |= todos.get(&x.file_name().to_string_lossy().to_string()).is_some_and(|s| prot.contains(s));
            }
            // Particiones de este disco.
            for x in std::fs::read_dir(&base).into_iter().flatten().flatten() {
                if x.path().join("partition").exists() {
                    si |= todos.get(&x.file_name().to_string_lossy().to_string()).is_some_and(|s| prot.contains(s));
                }
            }
            if let Ok(b) = std::fs::read_to_string(base.join("loop/backing_file")) {
                let b = b.trim();
                si |= b == crate::boveda::IMAGEN || std::fs::metadata(b).is_ok_and(|m| m.rdev() != 0 && prot.contains(&kdev_de_st(m.rdev())));
            }
            if si {
                prot.insert(*d);
            }
        }
        if prot.len() == antes {
            break;
        }
    }
    (todos, prot)
}

/// Dispositivos de carácter que dan el disco en crudo (SCSI genérico, bsg, NVMe): número → el disco que dan.
fn caracteres() -> Vec<(u32, Vec<String>)> {
    let mut v = vec![];
    let discos = |p: PathBuf| -> Vec<String> { std::fs::read_dir(p).into_iter().flatten().flatten().map(|x| x.file_name().to_string_lossy().to_string()).collect() };
    for (clase, f) in [("scsi_generic", 0), ("bsg", 0), ("nvme-generic", 1), ("nvme", 2)] {
        for x in std::fs::read_dir(format!("/sys/class/{clase}")).into_iter().flatten().flatten() {
            let n = x.file_name().to_string_lossy().to_string();
            let Some(d) = std::fs::read_to_string(x.path().join("dev")).ok().and_then(|s| kdev(&s)) else { continue };
            let ds = match f {
                0 => discos(x.path().join("device/block")),
                // ngXnY → nvmeXnY
                1 => vec![n.replacen("ng", "nvme", 1)],
                // controlador nvmeX → sus espacios nvmeXnY
                _ => discos(x.path()).into_iter().filter(|d| d.starts_with(&format!("{n}n"))).collect(),
            };
            v.push((d, ds));
        }
    }
    v
}

fn llenar(m: &Mapas) {
    let (todos, prot) = clasificar();
    // Dispositivos de bloque: 1 = de Crewdeck, 2 = seguro. Los que no están (nuevos) se tratan como de Crewdeck.
    let mut vistos = HashSet::new();
    for d in todos.values() {
        let k = (1u64 << 32) | *d as u64;
        vistos.insert(k);
        mapa_poner(m.disp, &k.to_ne_bytes(), &(if prot.contains(d) { 1u32 } else { 2u32 }).to_ne_bytes());
    }
    let mut mayores = HashSet::new();
    for (d, discos) in caracteres() {
        let k = (2u64 << 32) | d as u64;
        vistos.insert(k);
        mayores.insert(d >> 20);
        let p = discos.iter().any(|x| todos.get(x).is_some_and(|n| prot.contains(n)));
        mapa_poner(m.disp, &k.to_ne_bytes(), &(if p { 1u32 } else { 2u32 }).to_ne_bytes());
    }
    // /dev/mem, /dev/kmem, /dev/port.
    for menor in [1u32, 2, 4] {
        let k = (2u64 << 32) | ((1u64 << 20) | menor as u64);
        vistos.insert(k);
        mapa_poner(m.disp, &k.to_ne_bytes(), &1u32.to_ne_bytes());
    }
    for k in mapa_claves(m.disp, 8) {
        let v = u64::from_ne_bytes(k[..8].try_into().unwrap_or([0; 8]));
        if !vistos.contains(&v) {
            mapa_borrar(m.disp, &k);
        }
    }
    for mj in &mayores {
        mapa_poner(m.mayores, &mj.to_ne_bytes(), &1u32.to_ne_bytes());
    }
    PROTEGIDOS.store(prot.len() as u64, Ordering::Relaxed);
    // Raíces: el ayudante, el núcleo, y los servicios del sistema que tocan discos.
    let mut raices: Vec<i32> = vec![std::process::id() as i32];
    raices.extend(crate::quien::pids_principales(&SERVICIOS));
    raices.extend(crate::quien::pid_nucleo());
    let mut puestas = HashSet::new();
    for p in raices {
        if let Some((_, ini)) = crate::quien::stat_de(p) {
            puestas.insert(p as u32);
            mapa_poner(m.raices, &(p as u32).to_ne_bytes(), &ini.to_ne_bytes());
        }
    }
    for k in mapa_claves(m.raices, 4) {
        if !puestas.contains(&u32::from_ne_bytes(k[..4].try_into().unwrap_or([0; 4]))) {
            mapa_borrar(m.raices, &k);
        }
    }
    // Procesos cuyo entorno y memoria no puede mirar nadie más: Crewdeck, sus unidades y los de los agentes.
    let mut prot_p = HashSet::new();
    for p in crate::quien::pids_protegidos() {
        if let Some((_, ini)) = crate::quien::stat_de(p) {
            prot_p.insert(p as u32);
            mapa_poner(m.protegidos, &(p as u32).to_ne_bytes(), &ini.to_ne_bytes());
        }
    }
    for k in mapa_claves(m.protegidos, 4) {
        if !prot_p.contains(&u32::from_ne_bytes(k[..4].try_into().unwrap_or([0; 4]))) {
            mapa_borrar(m.protegidos, &k);
        }
    }
    let mut obs: HashSet<u32> = HashSet::from([1u32]);
    obs.extend(crate::quien::pids_principales(&["systemd-journald.service"]).into_iter().map(|p| p as u32));
    for o in &obs {
        mapa_poner(m.observadores, &o.to_ne_bytes(), &1u32.to_ne_bytes());
    }
    for k in mapa_claves(m.observadores, 4) {
        if !obs.contains(&u32::from_ne_bytes(k[..4].try_into().unwrap_or([0; 4]))) {
            mapa_borrar(m.observadores, &k);
        }
    }
    poner_exes(m.exes_docker, &DOCKER_EXES);
    let mut exes = HashSet::new();
    for h in HERRAMIENTAS {
        if let Ok(x) = std::fs::metadata(h) {
            let mut k = [0u8; 16];
            k[..8].copy_from_slice(&x.ino().to_ne_bytes());
            k[8..].copy_from_slice(&(kdev_de_st(x.dev()) as u64).to_ne_bytes());
            exes.insert(k.to_vec());
            mapa_poner(m.exes, &k, &1u32.to_ne_bytes());
        }
    }
    for k in mapa_claves(m.exes, 16) {
        if !exes.contains(&k) {
            mapa_borrar(m.exes, &k);
        }
    }
}

/// Uevents del kernel: un dispositivo de bloque nuevo se clasifica al momento (mientras tanto, nadie más que Crewdeck
/// y udev puede abrirlo).
fn escuchar_uevents() {
    if ESCUCHA.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        // AF_NETLINK = 16, SOCK_DGRAM = 2, NETLINK_KOBJECT_UEVENT = 15
        let fd = unsafe { socket(16, 2 | 0o2000000, 15) };
        if fd < 0 {
            ESCUCHA.store(false, Ordering::SeqCst);
            return;
        }
        let mut sa = [0u8; 12];
        sa[0..2].copy_from_slice(&16u16.to_ne_bytes());
        sa[8..12].copy_from_slice(&1u32.to_ne_bytes());
        if unsafe { bind(fd, sa.as_ptr(), 12) } != 0 {
            unsafe { close(fd) };
            ESCUCHA.store(false, Ordering::SeqCst);
            return;
        }
        let mut b = vec![0u8; 16384];
        loop {
            let n = unsafe { recv(fd, b.as_mut_ptr(), b.len(), 0) };
            if n <= 0 {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            let t = &b[..n as usize];
            if t.windows(16).any(|w| w == b"SUBSYSTEM=block\0") || t.windows(12).any(|w| w == b"SUBSYSTEM=bd") {
                if let Some(c) = CARGADO.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    llenar(&c.mapas);
                } else {
                    PEDIDO.store(true, Ordering::Relaxed);
                }
            }
        }
    });
}

/// Cada 5 s (lo llama el vigía): vuelve a clasificar, mira que el programa siga puesto y anota lo negado.
pub fn revisar() {
    let mut negados = vec![];
    {
        let mut g = CARGADO.lock().unwrap_or_else(|e| e.into_inner());
        let Some(c) = g.as_mut() else {
            drop(g);
            if crate::guardia::activo() && disponible().is_ok() {
                if let Err(e) = encender() {
                    crate::guardia::anotar("crudo_error", true, &format!("No se pudo poner la protección de la lectura en crudo del disco: {e}"), Value::Null, Some("crudo_error".into()));
                }
            }
            return;
        };
        llenar(&c.mapas);
        let mut v = [0u8; 8];
        mapa_leer(c.mapas.cuenta, &0u32.to_ne_bytes(), &mut v);
        let n = u64::from_ne_bytes(v);
        if n == c.cuenta_antes {
            c.sin_cambio += 1;
            if c.sin_cambio == 3 {
                crate::guardia::anotar("crudo_quitado", true, "La protección de la lectura en crudo del disco dejó de funcionar (alguien quitó el programa del kernel): se vuelve a poner", Value::Null, Some("crudo_quitado".into()));
            }
        } else {
            c.sin_cambio = 0;
        }
        c.cuenta_antes = n;
        let quitar = c.sin_cambio >= 3;
        for k in mapa_claves(c.mapas.negados, 4) {
            let mut v = [0u8; 32];
            if mapa_leer(c.mapas.negados, &k, &mut v) {
                negados.push((u32::from_ne_bytes(k[..4].try_into().unwrap_or([0; 4])), v));
            }
            mapa_borrar(c.mapas.negados, &k);
        }
        if quitar {
            drop(g);
            apagar();
            let _ = encender();
        }
    }
    for (pid, v) in negados {
        let clave = u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8]));
        let uid = u32::from_ne_bytes(v[8..12].try_into().unwrap_or([0; 4]));
        let comm = String::from_utf8_lossy(&v[16..32]).trim_end_matches('\0').to_string();
        let que = describir(clave);
        let exe = crate::quien::exe_de(pid as i32);
        let prog = if exe.is_empty() { comm.clone() } else { exe.clone() };
        let usuario = std::fs::read_to_string("/etc/passwd").ok().and_then(|s| s.lines().find_map(|l| {
            let c: Vec<&str> = l.split(':').collect();
            (c.get(2).and_then(|x| x.parse::<u32>().ok()) == Some(uid)).then(|| c[0].to_string())
        })).unwrap_or_else(|| format!("uid {uid}"));
        crate::guardia::anotar(
            "acceso_denegado",
            true,
            &format!("Se impidió {que}: {usuario} con {prog} (pid {pid})"),
            json!({ "ruta": que, "usuario": usuario, "uid": uid, "programa": prog, "orden": comm, "pid": pid, "crudo": true }),
            Some(format!("crudo:{uid}:{prog}:{clave}")),
        );
    }
}

fn describir(clave: u64) -> String {
    let tipo = clave >> 32;
    let d = (clave & 0xffff_ffff) as u32;
    match tipo {
        1 => format!("leer en crudo el dispositivo de bloque {}:{} (donde están los datos de Crewdeck)", d >> 20, d & 0xf_ffff),
        2 if d == (1 << 20) | 1 => "abrir /dev/mem (la memoria del equipo)".into(),
        2 => format!("abrir el dispositivo {}:{} (da el disco en crudo)", d >> 20, d & 0xf_ffff),
        3 => format!("leer la memoria del kernel o cargarle código (motivo {d} del kernel: /proc/kcore, kprobes, módulo sin firmar…)"),
        4 => "quitar un programa de BPF del kernel".into(),
        5 => format!("leer el entorno, la memoria o los descriptores del proceso {d} de Crewdeck (/proc/{d}/environ…)"),
        _ => "algo protegido".into(),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn numeros_de_dispositivo() {
        assert_eq!(kdev("253:1"), Some((253 << 20) | 1));
        assert_eq!(kdev("8:0\n"), Some(8 << 20));
        assert_eq!(kdev("x"), None);
        // st_dev de usuario: makedev(253, 1) = 0xfd01; makedev(259, 300) usa los bits altos.
        assert_eq!(kdev_de_st(0xfd01), (253 << 20) | 1);
        let st = ((259u64 & 0xfff) << 8) | (300u64 & 0xff) | ((300u64 & !0xff) << 12);
        assert_eq!(kdev_de_st(st), (259 << 20) | 300);
    }

    #[test]
    fn ensamblador_resuelve_saltos() {
        let mut a = Asm::default();
        a.salto(JEQ, R1, 0, 0, "b");
        a.mov(R0, 1);
        a.etiqueta("b");
        a.mov(R0, 0);
        let c = a.fin().unwrap();
        assert_eq!(c.len(), 24);
        assert_eq!(i16::from_le_bytes([c[2], c[3]]), 1);
        assert_eq!(c[1], 1);
    }

    #[test]
    fn btf_del_kernel_si_hay() {
        // En el contenedor de pruebas puede no haber BTF: entonces no se comprueba nada.
        let Ok(b) = Btf::cargar() else { return };
        assert!(b.campo("file", "f_inode").is_ok());
        assert!(b.campo("task_struct", "real_parent").is_ok());
        assert!(b.campo("task_struct", "group_leader").is_ok());
        assert!(b.campo("mm_struct", "exe_file").is_ok(), "exe_file dentro de una estructura anónima");
        assert!(b.buscar(12, "bpf_lsm_file_open").is_some());
    }
}
