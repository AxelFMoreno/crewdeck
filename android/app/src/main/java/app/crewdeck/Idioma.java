package app.crewdeck;

import android.content.Context;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Iterator;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Textos de la app en español o en inglés (decisión del proyecto, 2026-12-22). Cada persona elige el idioma de la app en
 * los ajustes de Android (idioma por app, Android 13 o más nuevo; si no, el del teléfono). El panel web usa la
 * preferencia de cada cuenta de Crewdeck.
 *
 * Usa el mismo diccionario que la web y el núcleo (web/idiomas/en.json, copiado a los assets al compilar) y el mismo
 * método que trTexto en app.js e idiomas.rs: la frase exacta; si no, una plantilla con datos ({1}, {2}…), cuyos datos
 * también se traducen si son una frase conocida; si no, por líneas, por frases, sin la puntuación del principio, por
 * partes « · » y como «Etiqueta: dato». Lo que no conoce se queda en español. Se aplica donde el texto sale a la
 * pantalla (setText, avisos, diálogos, notificaciones), no en cada cadena.
 */
final class Idioma {
    private Idioma() {}

    private static final class Plantilla {
        final Pattern re; final List<String> nombres; final String texto; String fijo; boolean[] libre;
        Plantilla(Pattern re, List<String> nombres, String texto) { this.re = re; this.nombres = nombres; this.texto = texto; }
    }

    private static final Pattern DATO = Pattern.compile("\\{(\\w+)\\}");
    private static final Pattern FRASES = Pattern.compile("(?<=[.:!?])\\s+(?=[¿¡A-ZÁÉÍÓÚ«])");
    private static final Pattern PUNTO_INI = Pattern.compile("^([.,;:)·]+\\s*)(\\S.*)$", Pattern.DOTALL);
    private static final Pattern PUNTO_FIN = Pattern.compile("^(.*\\S)(\\s*[·(,]+)$", Pattern.DOTALL);
    private static final Pattern ETIQUETA = Pattern.compile("^([^:]{1,40}): (.+)$", Pattern.DOTALL);
    private static final Pattern MEDIDA = Pattern.compile("^(\\d[\\d.,]*(?:\\s?[KMGTP]?i?B(?:/s)?)?) de (\\d[\\d.,]*(?:\\s?[KMGTP]?i?B(?:/s)?)?)$");
    private static final Pattern ES = Pattern.compile("[áéíóúñ¿¡]|(?:^|[\\s(«])(?:de|del|la|las|el|los|en|que|se|no|y|o|por|para|con|sin|un|una|su|sus|al|lo|es|ya|más|este|esta|ese|esa)(?=[\\s,.;:)»]|$)", Pattern.CASE_INSENSITIVE | Pattern.UNICODE_CASE);
    private static final Pattern PALABRA = Pattern.compile("(?:^|\\s)[a-záéíóúñü]{2,}[,.;:]?(?=\\s|$)");
    private static final Pattern LETRA = Pattern.compile("[A-Za-zÁÉÍÓÚáéíóúñÑ]");

    private static volatile boolean listo;
    private static Map<String, String> exactas = new HashMap<>();
    private static final Map<String, List<Plantilla>> grupos = new HashMap<>();
    private static final List<Plantilla> medio = new ArrayList<>();

    /** El idioma de la app: inglés si Android la pone en inglés; si no, español. */
    static String actual() {
        return "en".equals(Locale.getDefault().getLanguage()) ? "en" : "es";
    }

    /** Carga el diccionario si hace falta. Se llama al crear cada pantalla y servicio; es barato si ya está. */
    static void iniciar(Context c) {
        if (listo || !"en".equals(actual())) return;
        synchronized (Idioma.class) {
            if (listo) return;
            try (InputStream in = c.getApplicationContext().getAssets().open("idiomas/en.json")) {
                ByteArrayOutputStream b = new ByteArrayOutputStream();
                byte[] buf = new byte[65536];
                for (int n; (n = in.read(buf)) > 0; ) b.write(buf, 0, n);
                preparar(new JSONObject(b.toString("UTF-8")));
            } catch (Exception e) {
                exactas = new HashMap<>();
            }
            listo = true;
        }
    }

    private static void preparar(JSONObject j) {
        Map<String, String> d = new HashMap<>();
        for (Iterator<String> it = j.keys(); it.hasNext(); ) { String k = it.next(); d.put(k, j.optString(k)); }
        exactas = d;
        for (Map.Entry<String, String> e : d.entrySet()) {
            String k = e.getKey();
            Matcher m = DATO.matcher(k);
            if (!m.find()) continue;
            m.reset();
            StringBuilder re = new StringBuilder("^");
            List<String> nombres = new ArrayList<>(), trozos = new ArrayList<>();
            int ult = 0;
            while (m.find()) {
                trozos.add(k.substring(ult, m.start()));
                re.append(Pattern.quote(k.substring(ult, m.start()))).append("(.+?)");
                nombres.add(m.group(1));
                ult = m.end();
            }
            trozos.add(k.substring(ult));
            re.append(Pattern.quote(k.substring(ult))).append('$');
            String fijo = "";
            for (String t : trozos) if (t.trim().length() > fijo.length()) fijo = t.trim().isEmpty() ? fijo : t;
            if (fijo.isEmpty()) continue;
            // «{nav} en {so}», «De{1}»: con solo una palabrita fija casaría con cualquier frase (igual que en app.js).
            StringBuilder junto = new StringBuilder();
            for (int i = 0; i < trozos.size(); i++) junto.append(trozos.get(i));
            if (junto.toString().trim().matches("(?i)[a-záéíóúñ]{1,3}")) continue;
            Plantilla p = new Plantilla(Pattern.compile(re.toString(), Pattern.DOTALL), nombres, e.getValue());
            // Un dato entre comillas puede ser cualquier cosa; los demás no pueden ser prosa (ver prosa()).
            p.libre = new boolean[nombres.size()];
            for (int i = 0; i < nombres.size(); i++) {
                String a = trozos.get(i), b = trozos.get(i + 1);
                p.libre[i] = a.matches("(?s).*[«\"“]$") && b.matches("(?s)^[»\"”].*");
            }
            String pri = trozos.get(0), fin = trozos.get(trozos.size() - 1), llave;
            if (!pri.isEmpty()) {
                Matcher w = Pattern.compile("^(\\S+)\\s").matcher(pri);
                llave = w.find() ? "i:" + w.group(1) : "i1:" + pri.codePointAt(0);
            } else if (!fin.isEmpty()) {
                Matcher w = Pattern.compile("\\s(\\S+)$").matcher(fin);
                llave = w.find() ? "f:" + w.group(1) : "f1:" + fin.codePointBefore(fin.length());
            } else {
                p.fijo = fijo;
                medio.add(p);
                continue;
            }
            List<Plantilla> l = grupos.get(llave);
            if (l == null) grupos.put(llave, l = new ArrayList<>());
            l.add(p);
        }
    }

    private static String buscar(String s) {
        String t = exactas.get(s);
        if (t != null) return t;
        String[] p = s.split(" ");
        String[] llaves = { "i:" + p[0], "i1:" + s.codePointAt(0), "f:" + p[p.length - 1], "f1:" + s.codePointBefore(s.length()) };
        List<Plantilla> candidatas = new ArrayList<>();
        for (String l : llaves) { List<Plantilla> g = grupos.get(l); if (g != null) candidatas.addAll(g); }
        for (Plantilla x : medio) if (s.contains(x.fijo)) candidatas.add(x);
        for (Plantilla x : candidatas) {
            Matcher m = x.re.matcher(s);
            if (!m.matches()) continue;
            // Cada dato (igual que trBuscar en app.js): si es una clave, su traducción; si es prosa en español, solo vale
            // si se traduce entera; si no, tal cual. Entre comillas puede ser cualquier cosa.
            boolean vale = true;
            Map<String, String> vals = new HashMap<>();
            for (int i = 0; i < x.nombres.size() && vale; i++) {
                String v = m.group(i + 1), tv = exactas.get(v);
                if (tv == null && !x.libre[i] && prosa(v)) {
                    tv = v.length() < s.length() ? completo(v) : null;
                    if (tv == null) vale = false;
                }
                vals.put(x.nombres.get(i), tv != null ? tv : v);
            }
            if (!vale) continue;
            Matcher r = DATO.matcher(x.texto);
            StringBuffer sb = new StringBuffer(); // StringBuilder aquí solo existe desde Android 14
            while (r.find()) { String v = vals.get(r.group(1)); r.appendReplacement(sb, Matcher.quoteReplacement(v != null ? v : r.group())); }
            r.appendTail(sb);
            return sb.toString();
        }
        return null;
    }

    /** ¿Prosa en español (y no un dato)? Dos o más palabras en minúscula, o un cambio de frase. */
    private static boolean prosa(String v) {
        Matcher m = PALABRA.matcher(v);
        int n = 0;
        while (m.find()) n++;
        return v.contains(" · ") || (ES.matcher(v).find() && (n >= 2 || FRASES.matcher(v).find()));
    }

    private static String completo(String n) {
        String r = buscar(n);
        if (r != null) return r;
        String[] frases = FRASES.split(n);
        if (frases.length > 1) {
            StringBuilder sb = new StringBuilder();
            boolean todas = true;
            for (String f : frases) { String t = buscar(f); if (t == null) { todas = false; break; } sb.append(sb.length() > 0 ? " " : "").append(t); }
            if (todas) return sb.toString();
        }
        Matcher m = MEDIDA.matcher(n);
        if (m.matches()) return m.group(1) + " of " + m.group(2);
        m = PUNTO_INI.matcher(n);
        if (m.matches()) { String t = completo(m.group(2)); if (t != null) return m.group(1) + t; }
        m = PUNTO_FIN.matcher(n);
        if (m.matches()) { String t = completo(m.group(1)); if (t != null) return t + m.group(2); }
        if (n.contains(" · ")) {
            String[] partes = n.split(" · ", -1);
            boolean alguna = false;
            boolean prosaSuelta = false;
            for (int i = 0; i < partes.length; i++) { String t = completo(partes[i]); if (t != null) { partes[i] = t; alguna = true; } else if (prosa(partes[i])) prosaSuelta = true; }
            if (alguna && !prosaSuelta) return String.join(" · ", partes);
        }
        m = ETIQUETA.matcher(n);
        if (m.matches()) {
            String a = buscar(m.group(1));
            if (a == null) { a = buscar(m.group(1) + ":"); if (a != null) a = a.replaceAll(":$", ""); }
            String d = completo(m.group(2));
            if (a != null && (d != null || !prosa(m.group(2)))) return a + ": " + (d != null ? d : m.group(2));
        }
        return null;
    }

    /** Traduce un texto que va a la pantalla; en español (o sin diccionario) lo devuelve igual. */
    static String t(CharSequence cs) {
        if (cs == null) return null;
        String s = cs.toString();
        if (!listo || exactas.isEmpty() || !"en".equals(actual())) return s;
        String n = s.trim().replaceAll("\\s+", " ");
        if (n.isEmpty() || !LETRA.matcher(n).find()) return s;
        if (s.trim().contains("\n") && !exactas.containsKey(n)) {
            String[] l = s.split("\n", -1);
            for (int i = 0; i < l.length; i++) if (!l[i].trim().isEmpty()) l[i] = t(l[i]);
            return String.join("\n", l);
        }
        String r = completo(n);
        if (r == null) return s;
        int a = 0, b = s.length();
        while (a < b && Character.isWhitespace(s.charAt(a))) a++;
        while (b > a && Character.isWhitespace(s.charAt(b - 1))) b--;
        return s.substring(0, a) + r + s.substring(b);
    }
}
