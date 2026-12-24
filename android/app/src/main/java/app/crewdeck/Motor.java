package app.crewdeck;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.os.Process;
import android.system.Os;
import android.system.OsConstants;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.concurrent.TimeUnit;
import java.util.zip.GZIPInputStream;

/**
 * Motor de las apps de servidor (fase 5, Android parte 2, B1): un Alpine en la carpeta privada de la app y PRoot para que
 * sus programas crean estar en «/». Sin root y sin Docker. PRoot va en el APK (`libproot.so`): Android no deja lanzar
 * programas guardados en los datos de la app, solo los de su carpeta de bibliotecas.
 */
final class Motor {
    static final String ALPINE = "3.25.1";
    private static final String BASE = "https://dl-cdn.alpinelinux.org/alpine/v3.25/releases/";
    private static final String SHA_ARM64 = "ec3045bc27d4fdb0a6f4405f7f8a71058477832225c03f853f062e949d442964";
    private static final String SHA_X86 = "b1382140c8e6c1b83d2aa7a1e2f1ea96d049110e9e75f79ea64af63ec0fa5a53";
    private static final int IMAGEN_MAX = 32 << 20, SALIDA_MAX = 256 << 10;
    private static final Object CERROJO = new Object();

    static final class Resultado {
        final int codigo;
        final String salida;
        Resultado(int codigo, String salida) { this.codigo = codigo; this.salida = salida; }
        boolean bien() { return codigo == 0; }
    }

    private final Context c;
    private final File carpeta, raiz, marca, temporal, proot, cargador;

    Motor(Context c) {
        this.c = c.getApplicationContext();
        carpeta = new File(c.getFilesDir(), "motor");
        raiz = new File(carpeta, "raiz");
        marca = new File(carpeta, "version");
        temporal = new File(carpeta, "tmp");
        File libs = new File(c.getApplicationInfo().nativeLibraryDir);
        proot = new File(libs, "libproot.so");
        cargador = new File(libs, "libproot-loader.so");
    }

    /** Por qué este teléfono no puede tener apps, o null si puede. */
    String noApto() {
        if (!Process.is64Bit()) return "Este teléfono es de 32 bits: las apps de servidor necesitan uno de 64.";
        if (!proot.canExecute() || !cargador.canExecute()) return "Esta versión de Crewdeck no trae el motor para este teléfono.";
        return null;
    }

    boolean listo() {
        try { return raiz.isDirectory() && ALPINE.equals(new String(Files.readAllBytes(marca.toPath()), StandardCharsets.UTF_8)); } catch (IOException e) { return false; }
    }

    File raiz() { return raiz; }

    /** Descarga Alpine, comprueba su sha256 y lo deja listo. Si ya lo estaba, no hace nada. */
    void preparar() throws Exception {
        synchronized (CERROJO) {
            if (listo()) return;
            String no = noApto();
            if (no != null) throw new IOException(no);
            boolean arm = Os.uname().machine.startsWith("aarch64");
            String arq = arm ? "aarch64" : "x86_64";
            if (!carpeta.isDirectory() && !carpeta.mkdirs()) throw new IOException("No se pudo crear la carpeta del motor");
            // Una raíz que ya existe puede tener datos de las apps: no se toca hasta que haya un camino para actualizarla.
            if (raiz.exists()) throw new IOException("El motor es de otra versión de Alpine y no se puede actualizar todavía");
            File tgz = new File(carpeta, "alpine.tar.gz"), nueva = new File(carpeta, "raiz.nueva");
            try {
                descargar(BASE + arq + "/alpine-minirootfs-" + ALPINE + "-" + arq + ".tar.gz", tgz, arm ? SHA_ARM64 : SHA_X86);
                borrar(nueva);
                if (!nueva.mkdirs()) throw new IOException("No se pudo crear la carpeta del motor");
                try (InputStream i = new GZIPInputStream(new BufferedInputStream(new FileInputStream(tgz), 1 << 16), 1 << 16)) { Tar.extraer(i, nueva); }
                escribir(marca, ALPINE);
                if (!nueva.renameTo(raiz)) throw new IOException("No se pudo colocar el sistema base");
            } finally {
                tgz.delete();
                borrar(nueva);
            }
        }
    }

    /** Lanza un programa dentro de Alpine. La salida va al archivo si se da; si no, se lee del proceso. */
    java.lang.Process lanzar(File registro, File pid, String... orden) throws IOException {
        java.lang.Process p = lanzar(registro, pid, Collections.emptyMap(), Collections.emptyList(), orden);
        p.getOutputStream().close();
        return p;
    }

    /**
     * Además, con variables de entorno propias (ahí van los secretos, no en la orden) y carpetas del teléfono que se ven
     * dentro (`ruta:/datos`). Quien llama cierra la entrada.
     */
    java.lang.Process lanzar(File registro, File pid, Map<String, String> entorno, List<String> enlaces, String... orden) throws IOException {
        if (!listo()) throw new IOException("El motor no está preparado");
        if (!temporal.isDirectory() && !temporal.mkdirs()) throw new IOException("No se pudo crear la carpeta temporal");
        ponerDns();
        List<String> l = new ArrayList<>();
        // PRoot hereda el pid de este shell: apuntado, se puede parar aunque la app se haya reiniciado entre medias.
        if (pid != null) l.addAll(Arrays.asList("/system/bin/sh", "-c", "echo $$ > \"$0\"; exec \"$@\"", pid.getPath()));
        l.addAll(Arrays.asList(proot.getPath(), "--kill-on-exit", "--link2symlink", "-0", "-r", raiz.getPath(),
                "-b", "/dev", "-b", "/proc", "-b", "/sys", "-w", "/root"));
        if (!enlaces.isEmpty()) new File(raiz, "datos").mkdir();
        for (String x : enlaces) l.addAll(Arrays.asList("-b", x));
        l.addAll(Arrays.asList(orden));
        ProcessBuilder b = new ProcessBuilder(l).redirectErrorStream(true).directory(carpeta);
        // Entorno propio: nada del de Android (LD_PRELOAD, ANDROID_*…) entra en Alpine.
        b.environment().clear();
        b.environment().put("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin");
        b.environment().put("HOME", "/root");
        b.environment().put("LANG", "C.UTF-8");
        b.environment().put("TMPDIR", "/tmp");
        b.environment().put("PROOT_LOADER", cargador.getPath());
        b.environment().put("PROOT_TMP_DIR", temporal.getPath());
        b.environment().putAll(entorno);
        if (registro != null) b.redirectOutput(ProcessBuilder.Redirect.appendTo(registro));
        return b.start();
    }

    /** Ejecuta una orden y espera a que termine; si se pasa del tiempo, la corta (código -1). */
    Resultado ejecutar(int segundos, String... orden) throws IOException, InterruptedException {
        return ejecutar(segundos, Collections.emptyMap(), Collections.emptyList(), "", orden);
    }

    /** `entrada` llega por la entrada estándar: lo que no debe verse en la lista de procesos. */
    Resultado ejecutar(int segundos, Map<String, String> entorno, List<String> enlaces, String entrada, String... orden) throws IOException, InterruptedException {
        File pid = File.createTempFile("orden", ".pid", carpeta);
        java.lang.Process p = null;
        try {
            p = lanzar(null, pid, entorno, enlaces, orden);
            // Si el programa ya se cerró, lo dice su código de salida.
            try (OutputStream e = p.getOutputStream()) { e.write(entrada.getBytes(StandardCharsets.UTF_8)); } catch (IOException ignorar) { }
            final InputStream in = p.getInputStream();
            final ByteArrayOutputStream o = new ByteArrayOutputStream();
            Thread t = new Thread(() -> {
                byte[] b = new byte[8192];
                int n;
                // Se sigue leyendo aunque ya no quepa: si no, el programa se quedaría parado al escribir.
                try { while ((n = in.read(b)) > 0) synchronized (o) { if (o.size() < SALIDA_MAX) o.write(b, 0, n); } } catch (IOException ignorar) { }
            }, "salida-motor");
            t.start();
            boolean acabo = p.waitFor(segundos, TimeUnit.SECONDS);
            if (!acabo) parar(p, pid);
            t.join(3000);
            synchronized (o) { return new Resultado(acabo ? p.exitValue() : -1, o.toString("UTF-8")); }
        } catch (InterruptedException e) {
            if (p != null) parar(p, pid);
            throw e;
        } finally {
            pid.delete();
        }
    }

    /** PRoot pasa por alto SIGTERM; con SIGQUIT mata todo lo que lanzó y termina. */
    static void parar(java.lang.Process p, File pid) {
        try {
            int n = Integer.parseInt(new String(Files.readAllBytes(pid.toPath()), StandardCharsets.UTF_8).trim());
            if (p.isAlive()) Os.kill(n, OsConstants.SIGQUIT);
            if (p.waitFor(5, TimeUnit.SECONDS)) return;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (Exception ignorar) { }
        p.destroyForcibly();
    }

    /** Para lo que quedó de una ejecución anterior de la app, si ese pid sigue siendo de PRoot. */
    static void pararViejo(File pid) {
        try {
            int n = Integer.parseInt(new String(Files.readAllBytes(pid.toPath()), StandardCharsets.UTF_8).trim());
            String orden = new String(Files.readAllBytes(new File("/proc/" + n + "/cmdline").toPath()), StandardCharsets.UTF_8);
            if (n != Process.myPid() && orden.contains("libproot.so")) Os.kill(n, OsConstants.SIGQUIT);
        } catch (Exception ignorar) { }
        pid.delete();
    }

    /** Quita Alpine con todo lo instalado. Los datos de las apps están en otra carpeta. */
    void quitar() throws IOException {
        synchronized (CERROJO) { borrar(carpeta); }
    }

    // ---------- Por dentro ----------

    /** Android no tiene /etc/resolv.conf: se escriben los DNS de la red de ahora (o dos públicos si no dice ninguno). */
    private void ponerDns() throws IOException {
        ConnectivityManager cm = c.getSystemService(ConnectivityManager.class);
        LinkProperties lp = cm.getLinkProperties(cm.getActiveNetwork());
        StringBuilder s = new StringBuilder();
        int n = 0;
        if (lp != null) for (InetAddress d : lp.getDnsServers()) {
            if (d.isLinkLocalAddress() || n++ >= 3) continue;
            s.append("nameserver ").append(d.getHostAddress()).append('\n');
        }
        if (s.length() == 0) s.append("nameserver 1.1.1.1\nnameserver 9.9.9.9\n");
        escribir(new File(raiz, "etc/resolv.conf"), s.toString());
    }

    private static void descargar(String url, File destino, String sha) throws Exception {
        HttpURLConnection h = (HttpURLConnection) new URL(url).openConnection();
        try {
            h.setConnectTimeout(15_000);
            h.setReadTimeout(30_000);
            if (h.getResponseCode() != 200) throw new IOException("Alpine no se pudo descargar (" + h.getResponseCode() + ")");
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            try (InputStream i = h.getInputStream(); OutputStream o = new FileOutputStream(destino)) {
                byte[] b = new byte[1 << 16];
                int n;
                long t = 0;
                while ((n = i.read(b)) > 0) {
                    if ((t += n) > IMAGEN_MAX) throw new IOException("La descarga de Alpine es más grande de lo esperado");
                    md.update(b, 0, n);
                    o.write(b, 0, n);
                }
            }
            StringBuilder s = new StringBuilder();
            for (byte x : md.digest()) s.append(String.format("%02x", x));
            if (!s.toString().equals(sha)) throw new IOException("La descarga de Alpine no coincide con la esperada");
        } finally {
            h.disconnect();
        }
    }

    private static void escribir(File f, String t) throws IOException {
        try (OutputStream o = new FileOutputStream(f)) { o.write(t.getBytes(StandardCharsets.UTF_8)); }
    }

    /** Borra una carpeta sin seguir los enlaces: apuntan a rutas de Alpine que aquí serían las del teléfono. */
    static void borrar(File f) throws IOException {
        Path p = f.toPath();
        if (!Files.exists(p, java.nio.file.LinkOption.NOFOLLOW_LINKS)) return;
        if (Files.isDirectory(p, java.nio.file.LinkOption.NOFOLLOW_LINKS)) {
            File[] l = f.listFiles();
            if (l != null) for (File x : l) borrar(x);
        }
        Files.delete(p);
    }
}
