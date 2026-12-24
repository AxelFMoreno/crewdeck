package app.crewdeck;

import android.app.Application;

/** Al arrancar el proceso (actividades y servicios): HTTPS con la huella fijada de Crewdeck (punto 7). */
public final class App extends Application {
    @Override
    public void onCreate() {
        super.onCreate();
        Fijada.instalar(this);
    }
}
