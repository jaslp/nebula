# Brechas: Nebulb 2 (vídeo) vs auditoría REA vs clon "Nebula"

> **Fuentes:** (1) el directo del vídeo (`video_ya-est-aqu-nebulb-2.md`, y su
> especificación en `especificacion-funcional.md`); (2) `../../avances.md` —
> auditoría REA de `nebulb2.exe`/`fblib.dll` y estado del clon al 28/11/2026;
> (3) estado leído del código del clon en `avances.md`.
>
> Cada fila: qué dice el vídeo, qué aporta la evidencia binaria, qué tiene el
> clon y qué acción se deriva.

---

## 1. Tabla de cruce por área

### 1.1 Apilado

| Aspecto | Nebulb 2 (vídeo) | Evidencia REA (`fblib.dll`) | Nebula actual | Brecha → acción |
|---|---|---|---|---|
| Modos de apilado | **Completo** (por defecto, "saca varias fotos"), **Vía Láctea**, **trazas**, **captura con Star Tracker** | Opciones `aligned stars` / `star trails` / sigma-clipping | Modo cielo (similitud + 3 grupos) y modo trazas (máx por canal) | **Falta modo "completo" como default** (selección automática) y modo **Star Tracker**; añadir flag de modo + ruta de decisión |
| Movimiento del cielo | Analiza el movimiento de las estrellas y corrige cada toma | — | Estimación de similitud (rotación/escala/traslación) + remuestreo | ✅ Cubierto (afín pendiente: distorsión) |
| Star Tracker | Sabe si la cámara se mueve; **no puede deshacer** lo hecho por el tracker | — | — | **Falta**: modo que asuma cámara estacionaria (alineación por metadata/identidad, no por estrellas) |
| Rechazo / limpieza | Observa cómo pasan las cosas por el cielo, rellena huecos | — | Centro robusto de 3 grupos intercalados, dispersión por mediana, clips de luminancia ×2 | ✅ Cubierto (máscara de rechazo visual pendiente) |
| Salida | De un mismo conjunto: **puntuales + trazas** (y versiones de meteoros) | — | Un conjunto → un modo a la vez | **Falta**: doble salida del mismo apilado (reusar alineación) |
| Foto base / maestra | Imagen base = central y última; **maestra seleccionable** (antes o después) para fundir el suelo | — | Muestra la primera si no hay apilado | **Falta**: selector de imagen base/maestra + ruta de fusión con el cielo |
| Momento del cielo | Elige la foto temporal que se muestra (primera, última…) | — | — | **Falta**: selector de "momento" en la salida de trazas |

### 1.2 Revelado (develop)

| Control | Nebulb 2 (vídeo) | Evidencia REA | Nebula actual | Brecha → acción |
|---|---|---|---|---|
| Contaminación lumínica | Sí, también sobre **trazas**; `GetLightPollutionReductionMax` | `GetLightPollutionReductionMax` (fblib) | **Pendiente** | Implementar; además normalización **durante** el apilado |
| Viñeteo | Sí (panel derecho) | `GetVignettingBestExponentialParams` | **Pendiente** | Parámetros exponenciales de la DLL |
| Refinado de máscara de cielo | Sí ("refinar cielo") | `UpdateSkyMask`, `SkyMaskRefinementSensitivity` | Sensibilidad → suavizado → reapilado (implementado) | Validar contra la sensibilidad de la DLL |
| Balance de blancos | Sí, deriva a tonos que fomentan el verde/verdea | `Convert_WBTemperature_*`, `Convert_WBTint_*` + ganancias Robertson | `wb.rs` / `wb_gains.rs` listos (variante B, matriz XYZ→cámara) | **Integrar en `develop.wgsl`** (pendiente #3) |
| Curvas tonales | Exposición, contraste, luces, sombras, blancos, negros, vibrance | `FUN_1803482b0` completa (LUT 160000, 20 bits, Bézier, cadena blancos→luces→negros→sombras→contraste) | `tone.rs` con réplica (sin compilar) | **Compilar, `cargo test`, integrar LUT** (pendiente #3); localizar aplicación `+0x1e60` (pendiente #1) |
| `DevelopmentParamType` | — | Encola comandos `{tipo,v1,v2}`; bitmask `0x3fe7c001fffff`; 3 modos; default por tipo | No identificado | **Mapear tipos** (pendiente #2) |
| Parámetros por defecto | — | 50 → tipos 23,28,32,42,64,67; 3 → 24; 100 → 31,35,60,66,69; resto 0 | — | Usar como defaults al mapear |
| Reset | — | Hilo de trabajo por `AdjustmentType` | — | Al cargar proyecto: `LoadProjectDevelopmentParams` |

### 1.3 UI / flujo / proyecto

| Aspecto | Nebulb 2 (vídeo) | Evidencia REA | Nebula actual | Brecha → acción |
|---|---|---|---|---|
| Paneles | **9** (3 grandes + 6 auxiliares fijos), laterales retráctiles | — | `egui` básico | Layout `Panel::left/right/bottom`, plegado de laterales |
| Adaptabilidad/táctil | Resolución total, botones táctiles, portátil | — | — | `ViewportBuilder` + controles sin ratón |
| Menú superior | Casi todas las acciones + atajos; importar imagen/carpeta, temas máscara/edición, apilado | — | — | Menú + atajos |
| 6 idiomas | DE/EN/ES/FR/IT/PT | — | — | i18n (opcional para el clon) |
| Proyecto | **Autocontenido**; mover originales OK; **actualizar ruta de imágenes**; guardar | — | — | **Formato de proyecto + reparación de rutas** |
| Carpeta de trabajo | Configurable (menú pre-apilado); default junto al proyecto; ~100 GB | — | — | Preferencia + aviso de espacio |
| Control de apilado | **Parar/reanudar**; cerrar y continuar; apagar el PC | — | Métricas, 2 slots GPU | **Cola persistible** (estado en disco) |
| Foto única | Importar 1 → botón → procesa y habilita todo | — | Previsualiza solo la primera imagen | **Ruta de procesado de 1 foto** |
| Licencias | Login online 1ª vez; 7 días offline | — | — | (Solo paridad Nebulb; no crítico para el clon) |

### 1.4 Motor

| Aspecto | Nebulb 2 | Nebula | Nota |
|---|---|---|---|
| CPU vs GPU | **CPU** (GPU solo renderiza pantalla; versión GPU avanzada **aparcada** por compatibilidad) | **GPU** wgpu/WGSL (stack + develop) | **Diferenciador del clon.** Métricas ya separadas (registro, encolado CPU, espera GPU) |
| RAW | `rawler` (librería externa) | `rawler` 0.8.0 | Paridad. Nota del vídeo: Nikon "alta eficiencia" sin soporte (espera a la librería); Canon CR3/R7, Sony, OM System sí |
| Interés | FITS en desarrollo; panorámicas largo plazo; timelapse #2 solicitado; Linux código hecho; cometa (preset existe, apilado sin trazas planeado) | — | Roadmap informativo |

---

## 2. Lista de acciones priorizada

### A. Apilado (núcleo)
1. **Modo "completo" por defecto** — selección automática del subconjunto/salidas.
2. **Doble salida** del mismo conjunto: puntuales + trazas (reusar alineación).
3. **Selector de imagen base/maestra** (antes o después del apilado) + fusión con el cielo.
4. **Selector de momento del cielo** para la salida de trazas.
5. **Modo Star Tracker** (cámara estacionaria; luz gestionada durante el apilado).
6. Pendientes REA ya documentados: **distorsión óptica + transformaciones afines**,
   **máscara de rechazo visual**, **validación de rendimiento/calidad con secuencias RAW reales**.

### B. Revelado
1. **Integrar `tone.rs`/`wb_gains.rs` en `develop.wgsl`** (LUT como textura/buffer) — pendiente #3.
2. **Localizar la aplicación de la LUT final** (`+0x1e60`: ¿por canal o luminancia?, ¿lineal o gamma?) y leer `_DAT_1807d85c0` — pendiente #1.
3. **Mapear `DevelopmentParamType`** y usar los defaults por tipo — pendiente #2.
4. **Contaminación lumínica** (también en trazas), **viñeteo exponencial** (`GetVignettingBestExponentialParams`), **refinado de máscara** — pendiente #4.
5. Compilar y pasar `cargo test` las réplicas (blancos = −100 no monótona en réplica).
6. Reutilizar buffers de entrada/salida/staging; pasar parámetros como estructura única.

### C. Flujo de proyecto
1. **Guardar/cargar proyecto autocontenido**; **actualizar ruta de imágenes**.
2. **Carpeta de trabajo configurable** + aviso de volumen.
3. **Parada/reanudación** del apilado con estado persistido.
4. **Pregunta de guardado** pre-apilado; **ruta de 1 foto**.

### D. UI
1. Paneles (izq entrada/salida, centro imagen, dcha herramientas, 3+3 fijos), laterales plegables.
2. Menú superior con atajos; adaptabilidad de resolución; soporte táctil.
3. (Opcional) i18n 6 idiomas.

### E. Diferenciador a documentar
- **GPU como motor de proceso** (no solo render): métricas, slots, teselado; justificar por qué
  `Nebula` lo saca donde Nebulb lo aparcó.