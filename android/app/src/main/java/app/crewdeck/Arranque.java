package app.crewdeck;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Al encender el teléfono (o al actualizar la app) vuelve a arrancar el servidor si lo era y el agente si está vinculado. */
public class Arranque extends BroadcastReceiver {
    @Override
    public void onReceive(Context c, Intent i) {
        Idioma.iniciar(c);
        Ajustes a = new Ajustes(c);
        if (a.servidorActivo()) Servidor.arrancar(c);
        if (a.vinculado()) Agente.arrancar(c);
        if (a.panelAvisos() && Avisos.haySesion(a.panelServidor())) Avisos.arrancar(c);
        Fotos.programar(c);
    }
}
