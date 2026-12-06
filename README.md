# Nebula

Aplicación de escritorio para apilar y revelar fotografías de astrofotografía
con aceleración GPU.

## Importar fotografías

- **Añadir imágenes** permite seleccionar varios archivos en una sola operación.
- **Importar carpeta** busca imágenes compatibles también en sus subcarpetas.
- También puedes arrastrar archivos a la ventana.
- Se admiten formatos habituales como JPG, PNG, TIFF, BMP, EXR y HDR, además de
  RAW de las principales marcas: Sony (ARW), Nikon (NEF/NRW), Canon (CR2/CR3),
  Olympus/OM System (ORF), Fujifilm (RAF), Panasonic (RW2), Pentax (PEF),
  Samsung (SRW) y DNG.
Al importar, se aplica la orientación EXIF de imágenes raster y RAW para
respetar la posición vertical u horizontal de la toma.

Las imágenes se procesan internamente como RGBA de punto flotante en espacio
lineal. Los RAW se decodifican, demosaican y calibran sin cuantizarlos a sRGB
durante la importación; el apilado y el revelado mantienen la precisión
flotante. La exportación convierte el resultado a sRGB y guarda PNG de 16 bits
por canal. Solo la vista previa se cuantiza a 8 bits para mostrarla en pantalla.

Los deslizadores del panel **Revelado**, a la derecha, actualizan una vista
previa reducida de hasta 1024 píxeles por lado mientras se arrastran; el cálculo
se ejecuta en segundo plano para no bloquear la interfaz. **Preparar resolución
completa** aplica los ajustes a todos los píxeles antes de habilitar la
exportación.

## Apilado

- **Cielo** detecta estrellas brillantes y estima una transformación de
  similitud (rotación, escala y traslación). Remuestrea con interpolación
  bilineal; los bordes sin cobertura se excluyen mediante una máscara de
  validez.
- El rechazo GPU calcula tres medias y RMS intragrupo intercalados; toma la
  mediana de medias como centro y la mediana de RMS como escala robusta
  aproximada, refina el recorte Sigma en dos iteraciones y promedia las muestras
  aceptadas. Para estimar dispersión y rechazar transitorios se recomiendan al
  menos seis imágenes.
- **Trazas** no alinea las estrellas y combina el máximo por canal, conservando
  su movimiento entre exposiciones.
- La **varita mágica** propone una máscara de cielo siguiendo el contraste del
  horizonte en una vista reducida y continua; el cálculo se ejecuta en segundo
  plano. Después se puede corregir con los pinceles **Añadir** y **Borrar**. La
  transición detectada se suaviza y el refinado posterior respeta los bordes
  cromáticos marcados.
- El procesamiento GPU divide la imagen en teselas que respetan los límites del
  adapter y usa dos slots de entrada/salida/readback para solapar trabajo. La
  interfaz muestra duración total, registro, preparación/encolado CPU y espera
  acumulada de GPU/readback.
- La máscara manual **Congelar suelo** combina el resultado con la primera toma
  por debajo de un horizonte horizontal ajustable y permite suavizar la unión.

La alineación cubre transformaciones de similitud moderadas, no distorsión
óptica, perspectiva ni deformaciones afines. La máscara de suelo es horizontal
y manual, no poligonal. La varita estima una silueta de horizonte, no es un
modelo semántico: puede necesitar correcciones en árboles, edificios, nubes o
escenas sin una línea de horizonte clara. Los tiempos mostrados no aíslan el
tiempo de ejecución del shader: para comparar rendimiento hacen falta
secuencias RAW de referencia y profiling GPU (por ejemplo RenderDoc o Nsight),
además de validación visual y de calidad del rechazo con imágenes conocidas.

## Desarrollo

```powershell
cargo run --release
```
