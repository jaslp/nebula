# Especificación funcional — Nebulb 2

> **Fuente:** transcripción del directo "¡¡Ya está aquí Nebulb 2!!"
> (`video_ya-est-aqu-nebulb-2.md`). Los números entre corchetes son el segmento
> aproximado del vídeo. Evidencia de binarios: `avances.md` (REA).

---

## 1. Producto y plataforma

- **Nebulb 2 es una aplicación nueva**, no una actualización cosmética de Nebulb 1:
  deconstruida y reconstruida desde cero a partir de dos años de feedback y de la
  propia experiencia del autor. La idea rectora: **menos preguntas, menos botones,
  más disfrute** — la complejidad técnica se la come la aplicación (p. ej. las
  opciones de ruido pre-apilado de Nebulb 1 "vuelan": Nebulb las decide) [20:00–22:00,
  68:00–70:00].
- **Distribución:** instalador Windows (10 u 11), **Windows ARM64** (compatibilidad;
  históricamente se usaba en máquina virtual) y **macOS DMG universal** (macOS 12
  Monterey o preferiblemente 13 Ventura; funciona en Apple Silicon e Intel)
  [06:00–10:00].
- **Experiencia homogénea entre plataformas:** mismo interfaz, mismas prestaciones;
  Mac y Windows rinden igual (la gestión de memoria del Mac es superior, admitido)
  [54:00–58:00, 38:00–40:00].
- **Licencia:** correo electrónico asociado; la primera activación/login **necesita
  internet**; después la licencia se mantiene **7 días offline** (renovable con una
  conexión puntual) [84:00–86:00]. Hasta **2 dispositivos** por licencia (p. ej. un
  Windows + un Mac; dos del mismo SO); Nebulb 1 y Nebulb 2 tienen licencias distintas
  (mismo equipo = 2 dispositivos) y se desactivan por correo + código de confirmación
  en cualquier momento [12:00–18:00].
- **Panel de licencia** en el menú superior derecho (información de licencia: fecha de
  creación, fin, caducidad de pruebas, derecho a actualizaciones) [92:00–94:00].

## 2. Interfaz y usabilidad

- **9 paneles** [12:00–14:00]:
  - 3 grandes: **panel izquierdo** (importación — entrada/configuración/salida),
    **panel central** (imagen), **panel derecho** (herramientas).
  - **3 superiores + 3 inferiores** auxiliares: fijos, sin scroll.
  - Los laterales son **retráctiles** (se pliegan hacia fuera).
- **Adaptabilidad total de resolución**; pensada para táctil/tabletas/portátiles
  (los botones se "mueven" sin tocarlos; el Magic Mouse sin rueda basta)
  [12:00–14:00, 30:00–32:00].
- **Menú superior**: prácticamente todas las acciones con atajos — importar imágenes,
  importar carpeta, temas de máscara, temas de edición, apilado, idioma… [18:00–20:00].
- **6 idiomas**: alemán, inglés, español, francés, italiano, portugués [18:00–20:00].

## 3. Proyecto e importación

- **Importación:** selección múltiple, importación de carpeta, arrastrar desde
  Finder/Explorador [18:00–22:00].
- **Resumen tras importar:** número de imágenes (902), hora total de captura
  (5 h 14 s 14 s) [22:00–24:00].
- **Proyectos autocontenidos:** las fotos originales pueden moverse de carpeta o
  borrarse y el proyecto sigue funcionando; para volver a necesitarlas:
  **Imagen → Actualizar ruta de imágenes** y señalar la carpeta (repara todas las
  rutas) [44:00–46:00].
- **Imagen maestra:** imagen con buena iluminación (p. ej. primer plano iluminado a
  parte) seleccionable **antes o después** del apilado; sirve para fusionarla con el
  cielo [24:00–26:00].
- **Exportación:** fichero estándar (TIF, JPEG…) de lo que se ve en pantalla
  [26:00–28:00].

## 4. Carpeta de trabajo, progreso y control de apilado

- **Carpeta de trabajo configurable** (menú anterior al apilado; hay opción de que
  Nebul la busque sola); por defecto asocia los datos de trabajo al sitio del
  proyecto. Toda la intermedia del apilado vive ahí [32:00–34:00, 36:00–38:00].
- **Volumen orientativo:** 900 fotos de 36 MP ≈ 80–100 GB en la tarjeta/proyecto
  [34:00–36:00].
- **Parada y reanudación:** botón de parar que es "una maravilla" — parar, cerrar la
  aplicación, continuar, apagar el equipo; todo queda guardado en la carpeta de
  trabajo [36:00–38:00].
- **Guardado de proyecto:** al apilado pregunta «¿quieres guardar el proyecto antes
  de apilar?» (conmutables); el vídeo lo guarda sin más preguntas [32:00–34:00].
- **ETA real en Mac (portátil):** 900 fotos → ~35 min de fase inicial + ~2 h de fase
  final ("2,5–3 h tranquilos"). Caso extremo documentado: **4074 fotos / 7,5 h /
  exposures de 6 s → ~3,5–4 h** en MacBook Pro; el equivalente virtualizado: 8–12 h
  para 2000 fotos [34:00–36:00, 116:00–118:00].

## 5. Apilado

- **Un único botón de apilado.** Nebulb 1 tenía dos (apilar / procesar una foto); el
  botón sobra: **se carga una foto y ya está** — una sola foto se procesa por la misma
  vía [32:00–34:00].
- **Modos de apilado** (las opciones son las mismas que Nebulb 1, "porque funcionan
  bien"): *procesado completo* (por defecto; del mismo conjunto saca varias imágenes),
  *Vía Láctea*, *lluvia de estrellas / trazas* [22:00–24:00].
- **Productividad:** de un conjunto de lluvias de estrellas se sacan "dos, tres o
  cuatro": una de trazas + una o dos versiones de meteoros [22:00–24:00].
- **Corrección del movimiento del cielo:** Nebulb **analiza el movimiento de las
  estrellas** y corrige la posición del cielo en todas las fotos; de ahí poder pasar de
  5 h de capturas a una imagen de estrellas puntuales y otra de trazas [24:00–26:00].
- **Star Tracker:** tipo de apilado "captura con Star Tracker" [72:00–76:00]:
  - Nebulb debe **saber si la cámara se mueve o no** (tracker montado o no).
  - Tiene en cuenta la **reducción de ruido** de forma parecida al modo normal.
  - Gestiona la **contaminación lumínica también durante el apilado**, no solo al final
    ("Nebul también tiene que gestionar la contaminación lumínica no solo al final,
    sino durante") [74:00–76:00].
- **Tracker + trazas no combinan:** si el tracker mueve la cámara como el cielo, las
  estrellas quedan quietas; Nebul no puede deshacer lo que hizo el tracker (no sabe cómo
  se moverían de verdad) → no hay trazas [90:00–92:00].
- **De un mismo conjunto** se obtiene tanto la imagen de estrellas puntuales como la de
  trazas; y el autor reencuadra eligiendo **la foto de qué momento del cielo** se muestra
  (la primera foto, las 22:40; la última, las 5:30…) — el meteoro sale "de la esquina"
  porque se elige el marco temporal [62:00–66:00].

## 6. Clasificación y revisión

- **Clasificación automática por el radiante:** Nebul cataloga los trazos:
  - **Meteoros** (verdes): convergen en el radiante principal.
  - **Satélites**: en el ejemplo, **1049**.
  - **Fantasmas**: **43**; objetos pequeños catalogables (posibles ruidos, artefactos,
    destellos de lente, meteoros muy tenues).
  - **Objetos raros / rojos**: no siguen el radiante — satélites puntuales que destellan
    al iluminarlas el sol, basura espacial, piedrecitas, meteoros de otra lluvia [42:00–44:00].
- **El radiante se ve "más gordo" de lo real** por la distorsión de la lente (14 mm):
  los rayos serían rectos ("rayos láser"); la corrección de distorsión es un objetivo
  futuro ("temporada 2") [40:00–42:00].
- **Revisión de meteoros:** clic en el objeto → comparación **original vs procesado por
  Nebul** (con/sin ecualización: "menos ruido, manteniendo el color"); navegación
  **atrás/adelante** por la secuencia (antes con teclas; ahora botones) y **botón central
  para volver al meteoro medio**; si dudas, se miran varias fotos a cada lado [44:00–48:00].
- **Mover a otra categoría** (p. ej. a satélite) con diálogo de confirmación [46:00–48:00].
- **Proyecto autocontenido + actualizar ruta:** ver §3 [44:00–46:00].

## 7. Revelado (controles citados)

- Habilitado **desde el primer momento** (antes de apilar) y también después; el
  viñeteo ya está integrado en el revelado (antes estaba otro sitio) [30:00–32:00].
- Controles que aparecen al tocarlos:
  - **Reducción de contaminación lumínica** — también sobre **trazas** ("¿quién dijo que
    no se podía reducir la contaminación lumínica a los Star Trails?") [64:00–66:00].
  - **Ganancia del cielo** ("sería una ganancia sobre el cielo").
  - **Uniformidad** — aplana la imagen; es una **corrección de viñeteo centrada en la luz
    presente** en la imagen, no en el viñeteo óptico de la lente (aunque también lo
    corrige en los laterales) [50:00–52:00].
  - **Reducción/atenuación de estrellas** — **atenúa**, no elimina del todo (quitarlas
    del todo "no acaba de convencer"); hay casos que sí se juegan a quitar muchas [50:00–52:00].
  - **Resplandor** — halo **proporcional a la intensidad** de cada meteoro; recupera la
    naturalidad perdida al segmentar/procesar el meteoro; se puede exagerar según gusto
    [52:00–56:00].
  - **Exposición, contraste, temperatura/cálido** ("me he pasado de cálido… a este
    absoluto") [64:00–68:00].
  - **Balance de blancos** derivado hacia tonos que fomentan el verde/verdea del sensor
    (Nikon) — el "verde" se discute con el chat [70:00–76:00].
- Los controles funcionan también sobre **trazas** [64:00–68:00].

## 8. Máscara, fusión cielo/suelo e imagen maestra

- **Máscara pintada a mano**: se va marcando el suelo (con árboles y hojas: "tampoco
  hay que ser purista"); en pantalla se ve **dura/binaria**, pero la **fusión de Nebul
  parte de ahí y trabaja con máscaras de muchísima resolución y muy progresivas** para
  suavizar la transición suelo–cielo — es "la parte que más se suele atragantar" [26:00–30:00].
- **Vegetación**: las hojas se mueven y no están definidas; la fusión lo suaviza [26:00–28:00].
- **Vegetación/máscaras en la lista de mejoras** del autor [120:00–122:00].
- **Imagen maestra** para el suelo iluminado: se captura aparte (p. ej. con tracker:
  se hace la composición, se dispara una foto del suelo y se incorpora como imagen
  maestra) y se fusiona luego con la del cielo [24:00–26:00, 72:00–74:00].
- **Exportar solo el cielo** (la imagen del cielo, recortada) [88:00–90:00].

## 9. Flujo de una sola foto

- Importar **una** foto → botón de apilado → Nebul la procesa y **habilita todos los
  controles**: reducción de contaminación lumínica, del cielo, de objetos voladores,
  fusión… procesado completo de foto individual [32:00–34:00].
- Con una foto no hay "objetos voladores potenciales" que Nebul pueda deducir [32:00–34:00].

## 10. Formatos de entrada

- **RAW**: decodificación con **librería externa** (no nativa) [106:00–110:00].
- **Compatible**: Nikon (lossless, con pérdidas y normal), **Sony** (incluido CR3 de
  la R7 — la v1 tenía uno de Sony incompatible, la v2 sí), Canon (CR3/CR3 de la R7,
  "te diría que sí"), Olympus/OM System [88:00–90:00, 110:00–114:00].
- **NO compatible**: el modo **"alta eficiencia" (high efficiency)** de compresión RAW
  de las Nikon nuevas (Z8) — único caso identificado; se espera a que avance la
  librería externa (planes B propios) [106:00–110:00, 112:00–114:00].
- **OM System Live Composite** (apilado in-cámara de 4000 fotos): **no sirve de
  entrada** — Nebul necesita ver cómo se mueven las cosas por el cielo; si la cámara
  ya apiló, el procesado lo hace antes [80:00–82:00].
- **FITS**: en desarrollo ("están ahí… ya hablaremos") [96:00–98:00].

## 11. Problemas y límites conocidos

- **Hot pixels en vórtices** (star trails + zoom): los hot pixels no se mueven con las
  estrellas; el vórtice es zoom + movimiento y esa diferencia expone los píxeles calientes
  (más en verano). Mitigación actual: poca contaminación lumínica. **Arreglo anti-hot
  pixels en cabeza de Nebul 2** [104:00–108:00].
- **Darks**: opcionales en astro de paisaje ("soy antidarks"); Nebul 0 importaba darks y
  bias con botones, Nebul 1 los eliminó, Nebul 2 también. Mejoran algo (espacio profundo
  con cámaras refrigeradas) pero exigen control térmico: darks a temperatura distinta de
  la captura arruinan la foto ( anecdroma del eclipse) [116:00–120:00].
- **Máscaras con vegetación**: "lo tengo en la lista" — fusión cielo/suelo imperfecta con
  hojas [120:00–122:00].
- **Exposición recomendada para lluvias**: 6–8–10 s como máximo; cuantas más fotos mejor
  (aunque las procese todas) [122:00–124:00].

## 12. Notas de rendimiento / uso real

- 900 fotos de 36 MP ≈ 100 GB de proyecto; Mac (M) las procesa en ~2,5–3 h; fase 1 ~35 min.
- 4074 fotos (7,5 h, 6 s) → ~3,5–4 h en MacBook Pro; en VM Windows: 8–12 h para 2000.
- GPU: la versión GPU avanzada existe (ventaja en Windows) pero está **aparcada** por
  compatibilidad y para priorizar funciones nuevas; la UX es idéntica en Mac y Windows.

## 13. Para el clon "Nebula" — checklist de paridad

**Flujo de proyecto**
- [ ] Guardar/cargar proyecto **autocontenido**; **actualizar ruta de imágenes**.
- [ ] **Carpeta de trabajo** configurable (default: junto al proyecto) + aviso de volumen.
- [ ] **Parar/reanudar** el apilado con persistencia (cerrar y continuar).
- [ ] Pregunta «guardar proyecto antes de apilar».

**Apilado**
- [ ] **Un solo botón**; foto única procesada por la misma vía.
- [ ] Modos: **completo (default)**, Vía Láctea, trazas, **Star Tracker** (sabe si la
      cámara se mueve; luz durante el apilado).
- [ ] Doble salida del mismo conjunto: **puntuales + trazas**.
- [ ] Elección del **momento del cielo** a mostrar (primera/última foto…).

**Clasificación**
- [ ] **Radiante**: catalogar meteoros/satélites/fantasmas/raros.
- [ ] Revisión **prev/next + central**; original vs procesado; mover de categoría.

**Revelado**
- [ ] Controles: contaminación lumínica, ganancia de cielo, uniformidad, atenuación de
      estrellas, resplandor proporcional, exposición/contraste/temperatura, viñeteo.
- [ ] Disponibles **antes y después** de apilar; también sobre trazas.

**Máscara/fusión**
- [ ] Máscara pintada a mano (capas cielo + sobre-horizonte); **fusión con máscara
      progresiva de alta resolución**; imagen maestra para el primer plano; exportar solo cielo.