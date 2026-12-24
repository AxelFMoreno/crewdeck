package app.crewdeck.monitor;

import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.widget.TextView;

/** Colorea solo el punto «●» inicial de un texto (estado del equipo). */
final class SpannableColor {
    private SpannableColor() { }
    static void pintarPunto(TextView t, int color) {
        CharSequence s = t.getText(); int i = s.toString().indexOf('●'); if (i < 0) return;
        SpannableString sp = new SpannableString(s);
        sp.setSpan(new ForegroundColorSpan(color), i, i + 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        t.setText(sp);
    }
}
