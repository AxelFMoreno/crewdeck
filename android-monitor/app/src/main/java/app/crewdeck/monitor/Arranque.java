package app.crewdeck.monitor;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Abre Crewdeck Monitor al encender la tablet. */
public class Arranque extends BroadcastReceiver {
    @Override public void onReceive(Context c, Intent i) {
        Intent a = new Intent(c, Principal.class);
        a.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        c.startActivity(a);
    }
}
