---
name: nebulb
description: Funcionamiento de Nebulb 2 (astrofotografía de apilado; referencia
  Qt6/QML — nebulb2.exe + fblib.dll) como especificación funcional para el clon
  "Nebula" en Rust (eframe/wgpu + WGSL). Usar al diseñar o implementar apilado,
  revelado, máscaras, flujo de proyecto y UI del clon, y al contrastar el estado
  con la auditoría REA.
---

# Nebulb — especificación de funcionamiento

Referencia: el directo **"¡¡Ya está aquí Nebulb 2!!"** (canal Nebulb, 2:05:45, publicado
2025-08-11, 3,426 vistas — <https://www.youtube.com/watch?v=sD8gnHBycY0>), complementado con
la auditoría REA de `nebulb2.exe` / `fblib.dll` registrada en `avances.md`.

## Documentación

| Documento | Contenido |
|---|---|
| [references/especificacion-funcional.md](references/especificacion-funcional.md) | Especificación funcional completa: producto, UI, proyecto, apilado, clasificación, revelado, fusión/máscara, foto única, límites y roadmap. Citas por segmento del vídeo. |
| [references/brechas-vs-clon.md](references/brechas-vs-clon.md) | Cruce vídeo ↔ auditoría REA ↔ estado actual del clon: brechas y acciones priorizadas. |
| [references/video_ya-est-aqu-nebulb-2.md](references/video_ya-est-aqu-nebulb-2.md) | Transcripción completa por segmentos (fuente primaria). |
| `../../avances.md` | Auditoría REA (evidencia de binarios) + estado del clon Rust (28/11/2026). |

## Resumen del flujo Nebulb 2 (lo esencial)

1. **Importación** — fotos sueltas, carpetas o arrastrar desde el explorador; resumen
   automático tras importar (nº de imágenes, hora total de captura).
2. **Apilado** — un único botón. Modos: *procesado completo* (por defecto, mismo
   comportamiento que Nebulb 1), *Vía Láctea*, *trazas* y *captura con Star Tracker*.
   Nebulb analiza el movimiento de las estrellas y corrige la posición del cielo en cada
   toma. De un mismo apilado salen la imagen de **estrellas puntuales** y la de **trazas**.
3. **Clasificación** — los objetos se catalogan: meteoros (convergen en el radiante),
   satélites, "fantasmas" y objetos raros (no siguen el radiante). Revisión con
   navegación prev/next y botón central; comparación original vs procesado; mover a otra
   categoría con confirmación.
4. **Revelado** — disponible **antes y después** de apilar: reducción de contaminación
   lumínica, ganancia del cielo, uniformidad, atenuación de estrellas, resplandor,
   exposición, contraste, temperatura/balance de blancos, viñeteo.
5. **Fusión y máscara** — máscara cielo/suelo pintada a mano (dura en pantalla) pero la
   fusión trabaja con máscaras de **muy alta resolución y progresivas**; imagen maestra
   seleccionable para el primer plano; exportación del trozo de cielo.
6. **Proyecto** — autocontenido (las originales se pueden mover; «actualizar ruta de
   imágenes» repara); carpeta de trabajo configurable (~100 GB para 900 fotos 36 MP);
   parada/reanudación con todo persistido; licencia: primera activación online y 7 días
   offline.

> **Dato clave para el clon:** Nebulb 2 procesa **en CPU** (la GPU solo renderiza la
> pantalla; hay una versión GPU avanzada aparcada por compatibilidad). `Nebula`
> diferencia precisamente con GPU (wgpu/WGSL) — ver la tabla de brechas.