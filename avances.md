# Avances de auditoría — Nebulb (Qt6/QML, `nebulb2.exe`, `fblib.dll`)

---

## Estado del desarrollo — Clon Rust "Nebula" (28/11/2026)

> **Objetivo:** construir un `.exe` de Windows llamado `Nebula` en Rust que
> replique las funciones clave de Nebulb usando la GPU para el procesamiento
> pesado. Evidencia de comportamiento obtenida con REA sobre `nebulb2.exe` y
> `fblib.dll`.

### Importación RAW y precisión (28/11/2026)
- Se admite selección múltiple, importación recursiva de carpetas y arrastrar
  archivos. La lista incluye RAW de Sony, Nikon, Canon, Olympus/OM System,
  Fujifilm, Panasonic, Pentax, Samsung y DNG.
- RAW se decodifica, demosaica y calibra en espacio lineal con `rawler`; los
  fotogramas y las etapas GPU usan RGBA `f32`, sin cuantización intermedia a
  8 bits.
- La exportación PNG es de 16 bits por canal. La conversión a 8 bits queda
  limitada a la vista previa; imágenes SDR se linealizan al importar y se
  vuelven a codificar a sRGB al exportar.

### Apilado (implementación actual)
- Modo cielo: detección de estrellas brillantes, estimación de similitud
  (rotación, escala y traslación), remuestreo bilineal y máscara de cobertura.
- El shader combina mediante centro robusto de tres grupos temporales
  intercalados y dispersión robusta por mediana de grupos; clips por luminancia
  en dos iteraciones y promedia RGBA de las muestras aceptadas. El rechazo se
  desactiva si algún grupo tiene menos de dos muestras (menos de seis tomas).
- Modo trazas: composición de máximo por canal, sin alineación.
- El procesamiento GPU usa teselas limitadas por los buffers/workgroups del
  adapter y dos slots para encolar computación y readback. Las métricas separan
  registro, preparación/encolado CPU y espera acumulada de GPU/readback; no son
  una medición aislada de duración del shader.
- La máscara manual de suelo conserva la primera toma bajo una línea horizontal
  ajustable y permite feather. El editor añade capas independientes de cielo y
  sobre-horizonte con pinceles de añadir/borrar, autorrelleno limitado por radio y
  contraste, color/opacidad/visibilidad y limpieza por capa.
- Los radios de ambos pinceles y el de autorrelleno se guardan en
  `%APPDATA%\Nebula\brush-settings.ini` (con `%LOCALAPPDATA%` como alternativa).
  Las capas usan un byte por píxel y se muestran como una superposición; cambiar
  estilo/visibilidad no vuelve a apilar.
- Refinar cielo suaviza bordes según la sensibilidad y vuelve a calcular el
  apilado con esa máscara. Los indicadores de recorte de luces/sombras son
  superposiciones independientes (umbrales de visualización, no recuperación RAW).
- Limitaciones pendientes: distorsión óptica y transformaciones afines,
  máscara de rechazo visual y validación de rendimiento/calidad con secuencias
  RAW reales.

### Revelado: estado actual y evidencia REA (29/11/2026)

**Estado actual en Nebula (leído del código):**
- `shaders/develop.wgsl`: ganancias de balance de blancos, niveles y gamma sobre
  RGB; el alfa/cobertura permanece intacto. `tone.rs` aplica exposición, curvas
  tonales, intensidad y saturación después del pase GPU.
- `GpuContext::develop()` reutiliza el pipeline creado al inicializar `GpuContext`;
  procesa teselas limitadas por los buffers/workgroups del adapter y evita clonar
  el frame de origen. El readback por tesela sigue siendo síncrono.
- `main.rs`: una sola imagen puede previsualizarse y revelarse sin apilar. Con varias
  tomas, usa el apilado si está disponible; si no, solo muestra la primera. Los
  controles actualizan la vista previa al terminar el arrastre (o cambio de valor),
  con un breve debounce, y el botón permite forzar el revelado. Importar una imagen
  muestra inicialmente el original sin lanzar el revelado automáticamente. La
  textura de vista previa y el overlay conservan el aspecto y se limitan a 4096 px
  (o al máximo menor anunciado por la GPU); el frame de trabajo no se reduce.
- Siguen pendientes contaminación lumínica, viñeteo y refinado de máscara de cielo.

**Evidencia REA sobre `fblib.dll` (revelado):**
- API pública `fb::` (envoltorios finos sobre un motor singleton):
  `Get/SetDevelopmentParam`, `ResetDevelopmentParams(AdjustmentType, bool)`,
  `LoadProjectDevelopmentParams`, `Convert_WBTemperature_*`, `Convert_WBTint_*`,
  `GetLightPollutionReductionMax`, `GetVignettingBestExponentialParams`,
  `UpdateSkyMask`, `SkyMaskRefinementSensitivity`.
- `SetDevelopmentParam(tipo, v1, v2)` encola un comando (tipo 2) con
  `{tipo, v1, v2}` hacia el motor. Si el modo del motor (`+0x18e4`) es 1 o 2, el
  tipo es < 10 y el flag `+0x1870` está activo, el tipo se desplaza +43 (hay un
  segundo juego de parámetros; la función exacta de esa rama no está confirmada).
- `GetDevelopmentParam` lee de un almacén global los tipos 22–71 marcados en el
  bitmask `0x3fe7c001fffff`; el resto, del almacén según modo/flag.
- `ResetDevelopmentParams` lanza un hilo de trabajo que ejecuta el reset real,
  por grupo de ajustes (`AdjustmentType`).

**Balance de blancos (conversiones descompiladas, tablas leídas de la imagen):**
- Esquema común: relativo `rel` en [-1, 1] → `v = (rel + 1) / 2`, repartido en
  tramos lineales; cada tramo consume una fracción `v` y aporta unidades absolutas.
- Temperatura (inicio 2000 K, rango 2000–30000 K, 4 tramos, anchuras
  0.50 / 0.25 / 0.15 / 0.10):

  | Variante | Tramo 1 | Tramo 2 | Tramo 3 | Tramo 4 |
  |---|---|---|---|---|
  | A (pública, flag ≠ 0) | 5000 | 3000 | 3000 | 17000 |
  | B (la usa el modo manual del motor) | 3454.03 | 4545.97 | 3000 | 17000 |

  Con A: rel 0 → 7000 K; rel 0.5 → 10000 K. Con flag 0 devuelve `rel × 100`.
- Tinte (3 tramos, anchuras 0.17 / 0.66 / 0.17, aportes 50 / 100 / 50): variante A
  de −100 a 100 (rel 0 → 0); variante B de −112.99 a 87.01. Con flag 0, `rel × 100`.
- Las inversas (absoluto → relativo) están descompiladas y coinciden con la
  derivación analítica.

**Ganancias del balance de blancos (descompiladas: `FUN_180360660`):**
- Entrada en modo manual: temperatura y tinte en porcentaje (−100..100), más dos
  desplazamientos opcionales (`temp_shift`, `tint_shift`, también en porcentaje).
  Los modos 1 y 2 sustituyen temperatura y tinte por dos pares guardados en el
  motor (`+0x4f0/0x4f8` y `+0x4e0/0x4e8`; su significado, p. ej. «de cámara» o
  «automático», no está confirmado) y siguen el mismo camino.
- Pasos: (1) porcentaje → (K, tinte) con la **variante B** de `wb.rs` (0 % ≈
  5454 K y tinte −12.99); (2) límites K 2000–30000 y tinte −112.99–87.01;
  (3) `temp_shift`: en mired, hacia 33.3 mired (30000 K) si p > 0 o hacia 500 mired
  (2000 K) si p < 0, hasta el 80 % del recorrido; `tint_shift`: hacia +100 o −100,
  hasta el 50 %; (4) (K, tinte) → (x, y) por Robertson con escala de tinte 1/3000
  en el plano uv (igual que el SDK de DNG); (5) XYZ con Y = 1 → RGB de cámara con
  la matriz XYZ→cámara guardada en el motor (3×3 `f32` desde `+0x4ac`); (6)
  ganancias = G/R, 1, G/B, 1, divididas por la menor para que mínimo sea 1.
- Si el RGB de cámara del iluminante no es representable (R/G o B/G ≤ 1e-5), la
  DLL no actualiza las ganancias y conserva el último (K, tinte) válido
  (`+0x500/+0x508`). Al final reconvierte K y tinte a porcentaje.
- La tabla de Robertson (31 filas: mired, u, v, pendiente) está leída de la DLL
  (`0x1807a1b70`).

**Valores por defecto de parámetros (descompilado: `FUN_1803f6980`):**
- Sin proyecto cargado o con tipo ≥ 100, `GetDevelopmentParam` devuelve: 50 para los
  tipos 23, 28, 32, 42, 64 y 67; 3 para el 24; 100 para el 31, 35, 60, 66 y 69; 0
  para el resto. Hay hasta 100 tipos por conjunto y tres conjuntos (modos 0, 1 y 2);
  los tipos 43–52 tienen almacenes propios para los modos 1 y 2. Qué parámetro
  corresponde a cada número aún no está identificado.

**Curvas tonales: `FUN_1803482b0` (descompilada completa, 29/11/2026):**
- Construye las LUT de revelado a partir de los parámetros del motor. Cada valor es
  la **suma de dos parámetros guardados** (offsets `+0xbb0…` y `+0xfb8…`, separados
  siempre 0x408 bytes; qué es cada uno no está confirmado). Orden de almacenamiento
  (paso 0x18): exposición `+0xbb0`, contraste `+0xbc8`, luces `+0xbe0`, sombras
  `+0xbf8`, blancos `+0xc10`, negros `+0xc28`, vibrance `+0xc40`.
- Escalas: exposición en EV, limitada a [−5, 5], ganancia `g = 2^EV`. El resto en
  porcentaje: `p = (suma)·0.01` limitado a [−1, 1]; si |p| ≤ 1e-5 la curva no se
  construye (excepto contraste, ver abajo).
- Cada LUT usa un dominio de 160000 entradas (65536 para el rango normal y 94464
  más de margen por encima del blanco) con salida entera de 20 bits (0..1048575).
- **Blancos** (cerrado): `G = 2^(2·p)` si p ≤ 0 o `2^(2.5·p)` si p > 0;
  `salida[i] = i·(1 + (G−1)·W[i])`, y por encima del rango normal `salida = entrada·G`.
  `W[i]` es una tabla de pesos de 65536 floats (`DAT_180881ba8`) rellenada en
  tiempo de ejecución por otra función (sin localizar).
- **Negros** (cerrado salvo la tabla): `G = 2^(4·p)` si p ≤ 0 o `2^(2·p)` si p > 0;
  misma fórmula con su tabla `W` (`DAT_180881b48` para p ≥ 0, `DAT_180881bf0` para
  p < 0; sin localizar el relleno).
- **Exposición:** si EV ≤ 0 es lineal: puntos (0, 0) → (1048575, g·1048575). Si EV > 0
  usa puntos de control con hombro de luces: (0, 0), (32767.5/g, 32767.5),
  (65535·(1+0.1·b)/g, 65535·(1+0.1·b)), (58982, 58981.5), (65535·(1+0.5·a), mismo
  valor), con `a = g/4 − 1` (si g ≥ 4, si no 0) y `b = g/6 − 1` (si g ≥ 6, si no 0).
- **Luces / sombras / contraste** (puntos de control, curvas sin resolver). Cada
  punto es (x, y) en escala de 16 bits:
  - Luces: (0,0), (13107,13107), (22937,22937), (32767.5 − 30584.6·p,
    32767.5 + 30584.6·p), (49151,49151), (65535,65535).
  - Sombras: (0,0), (398,398), (8191.9 − 5560.8·p, 8191.9 + 5560.8·p), (10485,10485),
    (9338,9338), (8191,8191), (65535,65535).
  - Contraste: se usa `q = 0.55·p + 0.25` (con p = 0, q = 0.25: **siempre hay una
    curva S base**, no es identidad); puntos (0,0), (163,163),
    (1638.4·(1+q), 1638.4·(1−q)), (3276,3276), y en el segundo tramo
    (34405.9 − 31129.1·q, 34405.9 + 31129.1·q), (58981,58981), (65535,65535).
  - Con p = 0 todos los puntos de luces y sombras caen en la diagonal (identidad).
    Para que las curvas sean funciones monótonas hace falta el evaluador
    (`FUN_180351490`), que no está descompilado.
- **Vibrance:** LUT de 65536 floats aparte. Si p ≤ 0: puntos (0,0), (6553, 6553.5),
  (13107, 13107), (65535, 65535·(1+0.8·p)). Si p > 0: `g = 2^(4·p)`, puntos (0,0),
  (16383.75/g, 16383.75), (32767.5/g, 32767.5), (65535, 65535). Después multiplica la
  tabla por un vector de 4 constantes (`_DAT_1807d85c0`, sin leer).
- **Combinación:** las LUT activas (blancos, luces, negros, sombras, contraste, en el
  orden en que el código las apila) se encadenan: para cada entrada `i` se aplica
  cada LUT y el resultado de 20 bits se reconvierte a índice con otra tabla
  (`DAT_180881a70`) para la siguiente. Sin LUT activas, la final es la identidad
  (`DAT_180881a40`). La exposición va aparte. La final se vuelca a
  `curve_7_FINAL.csv` y cada curva a su CSV si hay carpeta de depuración.
- **Resolución (29/11/2026, segunda parte):** `FUN_180352d10` (float) y `FUN_180351490`
  (entera) son el mismo algoritmo: **curva de Bézier** de grado n = nº de puntos − 1
  con los puntos como polígono de control (la curva no pasa por ellos), muestreada en
  t = k/(m−1) con `m = min(param_7, Σ|Δx|)` y rellenada con tramos lineales entre
  muestras; antes de la primera y después de la última sigue la diagonal (pendiente 1)
  y se limita a [0, máx]. La versión entera suma 0.5. El valor por defecto de `param_7`
  no aparece en el código descompilado.
- **Rejilla de las LUT (`FUN_180339a40`, inicialización):** 160000 entradas que
  cubren x en 20 bits (1.0 = 65535, máximo 1048575 = 16×). `a40` (índice → x) es una
  Bézier con puntos (80000,80000), (159999,159999), (159999,1048575): identidad
  hasta ~80000 y comprimida después; `a70` (x → índice, 1048576 entradas) es la
  inversa: (80000,80000), (159999,159999), (1048575,159999). También crea una tabla
  cúbica tipo Lab (`f(t) = cbrt(t)`, con tramo lineal bajo 0.008856, 81920 entradas).
- **Tablas de pesos (Bézier float, máximo 1.0):** blancos `ba8` con puntos (0,0),
  (1048,0), (1048,1), (65535,1); negros p < 0 `bf0` con (0,1), (2621,1), (2621,0),
  (2621,0), (21626,0) y cero hasta 65535; negros p ≥ 0 `b48` con (0,1), (655,1),
  (655,0), (655,0), (13107,0) y cero hasta 65535. Valores de referencia: blancos
  0.89 en 32768; negros neg. 0.18 en 5000; negros pos. 0.21 en 2000.
- **Encadenado:** blancos → luces → negros → sombras → contraste (cada una solo si
  su curva se construyó). La exposición queda fuera de esa cadena; su LUT va aparte.
- Ayudantes aún sin descompilar: `FUN_180354e50/1803553f0` (volcado CSV) y el
  consumidor de `+0x1e60` (dónde se aplica la LUT final a los píxeles); constante del
  vibrance `_DAT_1807d85c0`; valor por defecto del nº de muestras.
- Otros hallazgos en cadenas: `highlightClipping`, `shadowClipping`,
  `highlightRecovery`, `Image::fb_scale_colors_highlight_recovery_{clip,normal,
  advanced}` y `Image::fb_chromatic_noise_reduction{,2}` (ruido cromático).

**Implementado (nuevos, pendientes de copiar al proyecto):**
- `src/wb.rs` y `src/wb_gains.rs`: temperatura y tinte, con tablas y ganancias
  [R, G, B, G2] a partir de una matriz XYZ→cámara. Tests de xy de referencia,
  desplazamientos, ganancias con matriz sRGB y mínimo = 1.
- `src/tone.rs`: constructor de curvas Bézier, pesos de blancos/negros, las curvas de
  blancos, luces, negros, sombras y contraste, la exposición (lineal con EV ≤ 0, con
  hombro de luces si EV > 0), el vibrance, la rejilla real de 160000 entradas
  (`grid`, `a40`/`a70`) y `develop_grid_lut`, que encadena las etapas igual que la DLL
  y devuelve la LUT final con salida de 20 bits (`lookup` para consultarla). También
  quedan versiones simplificadas de 65536 entradas (`develop_lut_65536`).
  Diferencias con la DLL: el nº de muestras de Bézier es propio, la exposición no se
  limita por arriba (su máximo no aparece en el código) y el vibrance va sin la
  constante `_DAT_1807d85c0` (no pude leerla: rea dejó de responder).
- Todo se verificó con réplicas en Python; **no se ha compilado ni ejecutado con
  `cargo test`**. En la réplica, blancos = −100 no es monótona; no he podido
  comprobar si es una peculiaridad real de Nebulb o un error de mi lectura.
- La tabla de Robertson de la DLL difiere de la publicada por Adobe en al menos un
  valor (fila 325: u = 0.24702 frente a 0.24792 de mi referencia); se usan los
  valores de la DLL tal cual.

**Pendiente de revelado (siguiente):**
1. Localizar dónde se aplica la LUT final (`+0x1e60`) a los píxeles (¿por canal o
   sobre luminancia?, ¿en lineal o con gamma?), cómo se usan las LUT de exposición y
   de vibrance, y leer `_DAT_1807d85c0` (necesita reabrir rea).
2. Lista de `DevelopmentParamType`: `FUN_18027ce80` solo encola comandos.
3. Integrar `tone.rs` y `wb_gains.rs` en `develop.wgsl` (subir la LUT como textura o
   buffer y aplicarla en el shader).
4. Reducción de contaminación lumínica, viñeteo exponencial y refinado de máscara
   de cielo.

**Mejoras pendientes al revelado:**
- Reutilizar buffers de entrada/salida y staging cuando las dimensiones no cambien.
- Pasar los parámetros de revelado como una estructura única para ampliar el
  pipeline sin cambiar firmas de llamadas.

### Herramientas y entorno (verificado)
- Directorio de trabajo: `C:\proyectos\nebula`, rama Git `feature/dev`,
  remoto `origin` `git@github.com:jaslp/nebula.git` (SSH).
  (Antes en `C:\Users\Usuario\AppData\Local\Temp\opencode\nebula`.)
- Toolchain instalada: `rustc 1.100.1`, `cargo 1.100.1`, en
  `%USERPROFILE%\.cargo\bin` (**no está en PATH**; invocar con ruta absoluta).
- Edición Rust 2024.
- GPU detectada: **NVIDIA GeForce RTX 3080**; CUDA 11.8 y 10.1 en
  `C:\Program Files\NVIDIA GPU Computing Toolkit\CUDA`.

### Crates y versiones confirmadas en el registro local
| Uso | Crate | Versión |
|---|---|---|
| GUI | `eframe`/`egui` | 0.37.0 |
| Compute GPU | `wgpu`/`wgpu-types` | 30.0.2 |
| Carga/guardado de imagen | `image` | 0.25.10 |
| Decodificación RAW | `rawler` | 0.8.0 |
| Diálogos de archivo | `rfd` | 0.15.4 |
| Sondeo GPU | `pollster` | 0.4.0 |
| Conversión de buffers | `bytemuck` | 1.25.2 |
| Errores | `anyhow` | 1.0.105 |
| Dependencia advertida por Cargo en la verificación actual | `serde_json` | — |

### Evidencia REA que guía el clon
Áreas confirmadas en los binarios de Nebulb: importación de frames, apilado
(aligned stars / star trails / sigma-clipping), refinamiento de cielo y máscara,
contaminación lumínica, revelado (develop), objetos voladores, blend, transform,
timeline, histograma y exportación. REA mantiene `fblib.dll` abierto.

### Archivos producidos (todos en `nebula/`)
| Archivo | Tamaño | Estado |
|---|---|---|
| `Cargo.toml` | — | manifiesto con las dependencias anteriores |
| `src/main.rs` | ~10.4 KB | GUI/flujo de trabajo; **migrado a eframe 0.37** (`fn logic`+`fn ui`, `Panel`, `CentralPanel::default_margins`) |
| `src/gpu.rs` | — | contexto wgpu, apilado robusto y develop en RGBA `f32`; **ya corregido a wgpu 30** |
| `src/image.rs` | — | importación de imagen y RAW, flujo lineal `f32`, histograma y exportación PNG de 16 bits |
| `src/stacking.rs` | — | alineación por similitud, remuestreo bilineal, validez, suelo manual y composición por máscara de cielo |
| `src/masks.rs` | — | capas de máscara, pinceles, relleno, refinado, overlays y persistencia de radios |
| `src/shaders/stack.wgsl` | — | shaders compute de cielo y composición de trazas |
| `src/shaders/develop.wgsl` | 932 B | shader compute de niveles/gamma |

### Estado de compilación anterior
- `cargo fetch` completado; **todas las dependencias compilan**.
- **`cargo build --release` -> cargo exit=0; `Finished release profile`.**
- **`C:\proyectos\nebula\target\release\nebula.exe` producido (~21,9 MB).**
- Los 5 errores de migración previos están **resueltos**: `src/main.rs` reescrito
  con `fn logic` + `fn ui`, `egui::Panel::left/bottom`, `CentralPanel::default_margins`,
  `show(ui, ...)`.
- Solo advertencias (no bloquean): `unused_must_use` en `gpu.rs`
  (`rx.recv()` no usado, líneas ~237 y ~369) y dependencias sin usar
  `chrono`, `serde`, `serde_json`.
- Ya aplicado: correcciones de `gpu.rs` a wgpu 30
  (`InstanceDescriptor::new_without_display_handle`,
  `RequestAdapterOptions.apply_limit_buckets: false`,
  `ExperimentalFeatures::disabled()`, `bind_group_layouts` como `Some(...)`,
  `entry_point: Some("main")`, sin `occlusion_query_set` en el compute pass,
  `device.poll(PollType::Wait{...})`, `get_mapped_range()` como `Result`) y de
  `image.rs` a `eframe::egui::ColorImage`.

### Validación del apilado actual
- `cargo fmt --all` completado.
- `cargo test`: 11 pruebas pasan, incluida la prueba GPU con teselado forzado
  que verifica readback en varios slots y tesela parcial.
- `cargo build --release`: compilación optimizada correcta.
- Única advertencia observada: dependencia `serde_json` sin uso.

### APIs de eframe/egui 0.37 confirmadas en el registro local (para la migración)
- `eframe::App`: `fn logic(&mut self, &egui::Context, &mut Frame)` (default) y
  `fn ui(&mut self, &mut egui::Ui, &mut Frame)` (obligatorio).
- Paneles: `egui::Panel::left(id).default_size(f32).resizable(bool).show(ui, …)`;
  `egui::Panel::bottom(id).default_size(f32).show(ui, …)`. `CentralPanel` **no**
  tiene `default()`: usar `CentralPanel::default_margins()` o `no_frame()`.
- `Context::request_repaint_after(Duration)` y `Context::load_texture(...)` siguen
  disponibles.
- Métodos de `Ui` confirmados: `ctx`, `painter`, `available_size`,
  `available_width`, `available_height`, `allocate_exact_size`,
  `centered_and_justified`, `add`, `label`, `heading`, `separator`, `horizontal`,
  `button`, `colored_label`.
- `egui::Image::new(source).fit_to_exact_size(Vec2)`, `egui::Slider::new(..).text(..).step_by(..)`,
  `egui::RichText::new(..).small().color(..)`, `ViewportBuilder::with_title/with_inner_size`
  confirmados.

### Próximo paso
1. `main.rs` migrado a eframe 0.37 y **`nebula.exe` construido** (cargo exit=0).
2. (Hecho en este turno) Subir cambios a GitHub `jaslp/nebula`, rama `feature/dev`.
3. Verificar ejecución del `.exe` (GUI GPU); opcionalmente silenciar advertencias
   (`let _ = rx.recv()...`; quitar `chrono`/`serde`/`serde_json` si no se usan).

### Comando de compilación (autoritativo)
`cd "C:\proyectos\nebula"; & "$env:USERPROFILE\.cargo\bin\cargo" build --release`

---

## Contaminación lumínica + objetos voladores (REA + implementación, 07/12/2026)

**Evidencia REA (`fblib.dll` + `nebulb2.exe`):**
- `fb::GetLightPollutionReductionMax` (0x1802614a0) devuelve el float de
  `DAT_180868ad0` = `0x40A00000` = **5.0** → tope del parámetro de reducción.
- `fb::Set/GetConfig_Extra_ExtendedLightPollutionLimit` (int): límite extendido
  de contaminación (config).
- `Merger::EstimateLightPollution_Basic(Mat, Mat, int, bool)` y
  `EstimateLightPollution_AdaptativeSurface` (TBB `parallel_for`, lambdas en
  0x180874320/810/9d0): estiman la superficie de contaminación (básica y
  adaptativa). No indexadas como procedures (miembros privados); algoritmo
  exacto sin descompilar.
- Flujo en el exe: "estimating light pollution (Image width/Total…)",
  "Light pollution estimated OK", "removing light pollution", "Light pollution
  removed OK", "Removing corrupt light pollution file" → la estimación se
  **cachea a archivo** y se reutiliza; eliminación por sustracción de la
  superficie estimada.
- Objetos voladores — API `fb::FlyingObjects_*`: `AreDetected`,
  `AutomaticRadiantClassification(+IsOnlySelectedObjects)`,
  `ClassifySelectionAs`, `ResetDefaultClassification`, `GetSummary`,
  `ExportReport`, `GetLastSelectedInfoStd`, `Set/GetDisplayedObjects`,
  `Set/GetDrawingModes`, `RefreshDisplayMasks`, `ReleaseAllGhosts`,
  `ReleaseUnselectedGhosts`, `SetSkyAlignment/GetSkyAlignment`,
  `DisableReviewImage/IsReviewImageEnabled/GetReviewImageIdxOffset`,
  `ClearSelection`. Config: `SetStackingConfigParams_FlyingObjects_Enabled`,
  `…_Sesitivity` (typo del binario). StarTrails: `Enabled/Fading/FadingMethod/
  FillGaps/GapSize/RemoveFlyingObjects/AutoStrayLightDetection/AutoTwilightDetection`.
  Etiquetas de clase: `METEOR`, `SATELLITE`, `METEORO`, `GHOST`; `packMeteor`,
  `packStarTrails`, `GPSSatellites`.

**Implementado en Nebula (commit `cd345e2`, push `feature/dev`):**
- **Contaminación lumínica** (`src/shaders/lp.wgsl` + `GpuContext::reduce_light_pollution`):
  superficie de fondo adaptativa en GPU. Pasos: (0) medias de luminancia por
  bloque 16×16 (alfa>0 = válido) por banda; (1/2) blur separable de la rejilla de
  bloques (radio `clamp(grid_w/4,4,64)`); (3) sustracción `rgb - superficie·k`,
  `k = reduction/5` (tope Nebulb 5.0), alfa intacto. Teselado por bandas como
  develop; readback síncrono por banda. Slider UI 0..5 en "Niveles"; se aplica
  antes del revelado (`develop_base`) → también afecta trazas. Param
  `light_pollution` en proyecto.
- **Objetos voladores** (`stack.wgsl` + `FlyingSettings`): en modo cielo, umbral
  `center_lum + sensitivity·robust_scale`; píxeles por encima se descartan del
  media; si todos los samples válidos son voladores → salida cero/alfa 0.
  Funciona cuando el clip sigma está desactivado (<6 tomas). Checkbox UI
  "Rechazar objetos voladores (cielo)" + slider sensibilidad 0.5..5 (def 2.0).
  Params stack ampliados (`flying_enabled`, `flying_sensitivity`). Keys de
  proyecto `flying_objects`/`flying_sensitivity`.
- **Verificado:** `cargo test` 69/69 (nuevos: `gpu_light_pollution_subtracts_background`,
  `gpu_flying_rejection_removes_transient_pixel`); `cargo build --release` exit 0.

**Pendiente / trade-offs:**
- Mapeo `k = reduction/5` y umbral voladores son **inferidos** (el algoritmo
  exacto de `EstimateLightPollution_*` no está descompilado). Validar contra
  secuencias reales.
- Clasificación METEOR/SATELLITE/GHOST y ghosts/review de Nebulb **no**
  implementados (solo rechazo binario). Siguiente incremento.
- LP relee la entrada dos veces (bloques + apply); optimizable manteniendo la
  entrada en VRAM entre passes. Rejilla de bloques pequeña (cabe en un tile).
- Modo trazas: sin rechazo de voladores (las trazas son el objetivo).
