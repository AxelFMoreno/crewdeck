package app.crewdeck;

import android.content.Context;

/** Versión de la app (sin BuildConfig, que el plugin nuevo ya no genera por defecto). */
final class BuildConfigVersion {
    static String nombre(Context c) {
        try { return c.getPackageManager().getPackageInfo(c.getPackageName(), 0).versionName; } catch (Exception e) { return "?"; }
    }
}
