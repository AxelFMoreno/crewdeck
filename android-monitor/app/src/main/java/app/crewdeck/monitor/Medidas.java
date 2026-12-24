package app.crewdeck.monitor;

import android.app.ActivityManager;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.TrafficStats;
import android.os.BatteryManager;
import android.os.Environment;
import android.os.StatFs;
import android.os.SystemClock;

import java.io.BufferedReader;
import java.io.FileReader;

/**
 * La medida de la propia tablet, en el formato del agente de Crewdeck (`monitoreo::analizar` en el núcleo), para que
 * salga en el monitoreo como un equipo más (y no como «sin respuesta»). En Android 4.4 `/proc/stat` sí se puede leer:
 * la CPU es la de toda la tablet.
 */
final class Medidas {
    private final Context c;
    private long antesT = -1, antesI;

    Medidas(Context c) { this.c = c.getApplicationContext(); }

    synchronized String tomar() {
        StringBuilder s = new StringBuilder();
        s.append("nucleos ").append(Runtime.getRuntime().availableProcessors()).append('\n');
        long[] cpu = cpu();
        if (cpu != null) {
            if (antesT >= 0 && cpu[0] > antesT) s.append("cpu ").append(antesT).append(' ').append(antesI).append(' ').append(cpu[0]).append(' ').append(cpu[1]).append('\n');
            antesT = cpu[0]; antesI = cpu[1];
        }
        ActivityManager.MemoryInfo m = new ActivityManager.MemoryInfo();
        ((ActivityManager) c.getSystemService(Context.ACTIVITY_SERVICE)).getMemoryInfo(m);
        s.append("mem MemTotal: ").append(m.totalMem / 1024).append('\n');
        s.append("mem MemAvailable: ").append(m.availMem / 1024).append('\n');
        s.append("encendido ").append(SystemClock.elapsedRealtime() / 1000).append('\n');
        Intent b = c.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        if (b != null) {
            int t = b.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Integer.MIN_VALUE);
            if (t != Integer.MIN_VALUE) s.append("temp ").append(t * 100).append('\n');
            int nivel = b.getIntExtra(BatteryManager.EXTRA_LEVEL, -1), escala = b.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
            int enchufe = b.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0);
            if (nivel >= 0 && escala > 0) s.append("bateria ").append(nivel * 100 / escala).append(' ').append(enchufe != 0 ? 1 : 0).append('\n');
        }
        long rx = TrafficStats.getTotalRxBytes(), tx = TrafficStats.getTotalTxBytes();
        if (rx >= 0 && tx >= 0) s.append("red ").append(rx).append(' ').append(tx).append('\n');
        try {
            StatFs fs = new StatFs(Environment.getDataDirectory().getPath());
            long total = fs.getBlockCountLong() * fs.getBlockSizeLong(), libre = fs.getAvailableBlocksLong() * fs.getBlockSizeLong();
            s.append("disco ").append(total).append(' ').append(total - libre).append(" /data\n");
        } catch (Exception ignorada) { }
        return s.toString();
    }

    /** {total, inactivo} en ticks desde el arranque (primera línea de /proc/stat). */
    private static long[] cpu() {
        BufferedReader r = null;
        try {
            r = new BufferedReader(new FileReader("/proc/stat"));
            String l = r.readLine();
            if (l == null || !l.startsWith("cpu ")) return null;
            String[] p = l.trim().split("\\s+");
            long total = 0;
            for (int i = 1; i < p.length; i++) total += Long.parseLong(p[i]);
            long inactivo = Long.parseLong(p[4]) + (p.length > 5 ? Long.parseLong(p[5]) : 0);
            return new long[] { total, inactivo };
        } catch (Exception e) {
            return null;
        } finally {
            if (r != null) try { r.close(); } catch (Exception ignorada) { }
        }
    }
}
