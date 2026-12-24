package app.crewdeck;

import android.system.ErrnoException;
import android.system.Os;

import java.io.EOFException;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

/** Lector de tar, lo justo para la imagen de Alpine: archivos, carpetas, enlaces y nombres largos (pax y GNU). */
final class Tar {
    private static final int BLOQUE = 512, TEXTO_MAX = 1 << 20;

    static void extraer(InputStream in, File raiz) throws IOException, ErrnoException {
        String base = raiz.getCanonicalPath();
        byte[] h = new byte[BLOQUE], buf = new byte[1 << 16];
        String nombreLargo = null, enlaceLargo = null;
        while (leerBloque(in, h)) {
            if (vacio(h)) return;
            comprobarSuma(h);
            long tam = octal(h, 124, 12);
            int modo = (int) octal(h, 100, 8) & 0777;
            char tipo = (char) (h[156] & 0xff);
            if (tipo == 'L' || tipo == 'K' || tipo == 'x') {
                byte[] d = texto(in, tam);
                if (tipo == 'L') nombreLargo = cadena(d, 0, d.length);
                else if (tipo == 'K') enlaceLargo = cadena(d, 0, d.length);
                else {
                    String n = pax(d, "path"), e = pax(d, "linkpath");
                    if (n != null) nombreLargo = n;
                    if (e != null) enlaceLargo = e;
                }
                continue;
            }
            String prefijo = h[257] == 'u' && h[262] == 0 ? cadena(h, 345, 155) : "";
            String nombre = nombreLargo != null ? nombreLargo : (prefijo.isEmpty() ? "" : prefijo + "/") + cadena(h, 0, 100);
            String enlace = enlaceLargo != null ? enlaceLargo : cadena(h, 157, 100);
            nombreLargo = enlaceLargo = null;
            boolean archivo = tipo == '0' || tipo == 0;
            File f = archivo || tipo == '5' || tipo == '2' || tipo == '1' ? dentro(base, raiz, nombre) : null;
            if (f == null) { saltar(in, rellenado(tam)); continue; }
            if (tipo == '5') {
                if (!f.isDirectory() && !f.mkdirs()) throw new IOException("No se pudo crear " + nombre);
                Os.chmod(f.getPath(), modo | 0700);
            } else if (tipo == '2') {
                f.delete();
                Os.symlink(enlace, f.getPath());
            } else {
                f.delete();
                if (tipo == '1') {
                    // Android no deja a las apps crear enlaces duros: se copia.
                    File de = dentro(base, raiz, enlace);
                    if (de == null) throw new IOException("Enlace no válido: " + nombre);
                    try (InputStream i = new FileInputStream(de); OutputStream o = new FileOutputStream(f)) {
                        int n;
                        while ((n = i.read(buf)) > 0) o.write(buf, 0, n);
                    }
                } else {
                    try (OutputStream o = new FileOutputStream(f)) {
                        long falta = tam;
                        while (falta > 0) {
                            int n = in.read(buf, 0, (int) Math.min(buf.length, falta));
                            if (n < 0) throw new EOFException("La imagen está cortada");
                            o.write(buf, 0, n);
                            falta -= n;
                        }
                    }
                    saltar(in, rellenado(tam) - tam);
                }
                Os.chmod(f.getPath(), modo | 0600);
                continue;
            }
            saltar(in, rellenado(tam));
        }
        throw new EOFException("La imagen está cortada");
    }

    /** El archivo dentro de la raíz, o null si es la propia raíz. Nada de «..» ni de salir por un enlace. */
    private static File dentro(String base, File raiz, String nombre) throws IOException {
        StringBuilder limpio = new StringBuilder();
        for (String p : nombre.split("/")) {
            if (p.isEmpty() || p.equals(".")) continue;
            if (p.equals("..")) throw new IOException("Ruta no válida en la imagen: " + nombre);
            limpio.append('/').append(p);
        }
        if (limpio.length() == 0) return null;
        File f = new File(raiz, limpio.substring(1)), padre = f.getParentFile();
        String real = padre.getCanonicalPath();
        if (!real.equals(base) && !real.startsWith(base + "/")) throw new IOException("Ruta no válida en la imagen: " + nombre);
        if (!padre.isDirectory() && !padre.mkdirs()) throw new IOException("No se pudo crear " + padre.getName());
        return f;
    }

    private static boolean leerBloque(InputStream in, byte[] b) throws IOException {
        int t = 0;
        while (t < b.length) {
            int n = in.read(b, t, b.length - t);
            if (n < 0) return false;
            t += n;
        }
        return true;
    }

    private static byte[] texto(InputStream in, long tam) throws IOException {
        if (tam < 0 || tam > TEXTO_MAX) throw new IOException("Cabecera de la imagen demasiado grande");
        byte[] d = new byte[(int) tam];
        if (!leerBloque(in, d)) throw new EOFException("La imagen está cortada");
        saltar(in, rellenado(tam) - tam);
        return d;
    }

    private static long rellenado(long tam) { return (tam + BLOQUE - 1) / BLOQUE * BLOQUE; }

    private static void saltar(InputStream in, long n) throws IOException {
        byte[] b = new byte[4096];
        while (n > 0) {
            int l = in.read(b, 0, (int) Math.min(b.length, n));
            if (l < 0) throw new EOFException("La imagen está cortada");
            n -= l;
        }
    }

    private static boolean vacio(byte[] h) {
        for (byte b : h) if (b != 0) return false;
        return true;
    }

    private static void comprobarSuma(byte[] h) throws IOException {
        long s = 0;
        for (int i = 0; i < h.length; i++) s += i >= 148 && i < 156 ? ' ' : h[i] & 0xff;
        if (s != octal(h, 148, 8)) throw new IOException("La imagen está dañada");
    }

    private static long octal(byte[] h, int de, int n) throws IOException {
        String s = cadena(h, de, n).trim();
        try { return s.isEmpty() ? 0 : Long.parseLong(s, 8); } catch (NumberFormatException e) { throw new IOException("La imagen está dañada"); }
    }

    private static String cadena(byte[] h, int de, int n) {
        int f = de;
        while (f < de + n && h[f] != 0) f++;
        return new String(h, de, f - de, StandardCharsets.UTF_8);
    }

    /** Registros pax: «largo clave=valor\n», con el largo en bytes. */
    private static String pax(byte[] d, String clave) throws IOException {
        for (int i = 0; i < d.length; ) {
            int e = i;
            while (e < d.length && d[e] != ' ') e++;
            int largo;
            try { largo = Integer.parseInt(new String(d, i, e - i, StandardCharsets.US_ASCII)); } catch (NumberFormatException x) { throw new IOException("La imagen está dañada"); }
            if (largo <= e - i + 1 || i + largo > d.length) throw new IOException("La imagen está dañada");
            String r = new String(d, e + 1, i + largo - e - 2, StandardCharsets.UTF_8);
            if (r.startsWith(clave + "=")) return r.substring(clave.length() + 1);
            i += largo;
        }
        return null;
    }
}
