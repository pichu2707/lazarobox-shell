[English](README.md) | **Español**

<p align="center">
  <img src="https://raw.githubusercontent.com/pichu2707/lazarobox-shell/main/docs/assets/lazarobox-shell-banner.png" alt="Lazarobox Shell" width="100%">
</p>

<p align="center">
  <img src="docs/assets/lazarobox-blink.gif" alt="Logotipo de Lazarobox: una caja de pantera que parpadea" width="96">
</p>

# 🚀 LAZAROBOX SHELL (`lazarobox-shell`)

[![CI](https://github.com/pichu2707/lazarobox-shell/actions/workflows/ci.yml/badge.svg)](https://github.com/pichu2707/lazarobox-shell/actions/workflows/ci.yml)

> Espacio de trabajo TUI con IA, agnóstico al dominio, para desarrolladores, analistas SEO/CRO e ingenieros de automatización industrial. Construido en **Rust**.

---

## 📸 Visión general y objetivo

**`lazarobox-shell`** es un espacio de trabajo unificado (_Workspace_) de terminal (TUI) ultrarrápido, modular e independiente escrita en **Rust**. Actúa como una interfaz centralizada para conversación con modelos de Inteligencia Artificial (locales y a través de CLIs), panes de terminal y ejecución de herramientas de automatización bajo aprobación del usuario.

![Paneles divididos, cambio de foco y chat de IA en lazarobox](docs/assets/overview.gif)

Aunque nace optimizada para flujos de trabajo en **Desarrollo de Software, SEO, CRO y Analítica Digital**, su núcleo está diseñado para ser **completamente agnóstico al dominio**, permitiendo escalar hacia sectores como **Automatización Industrial, IoT, Logística y Telemetría SCADA/PLC**.

---

## ✨ Principios de Diseño

- **⚡ Rendimiento e Integridad Cero-Latencia:** Desarrollada 100% en Rust utilizando `tokio` para asincronía y `ratatui` + `crossterm` para un renderizado TUI rápido y ligero.
- **🎯 Arquitectura Centrada en Proyectos:** Cada pestaña agrupa los panes de terminal y el chat de un proyecto. Planificado: dashboards básicos en el shell y lectura de datos, con la analítica como objetivo.
- **🤖 IA Multimotor:** Chat con los CLIs `claude`, `codex` y `gemini` y, por HTTP local, con `Ollama`, `LM Studio`, `llama.cpp` y `vLLM`. La API de OpenAI en la nube y `opencode` aún no tienen adaptador de chat.
- **🧩 Extensibilidad vía MCP (Model Context Protocol):** lazarobox usa los servidores MCP que configures y expone sus propias herramientas a los CLIs.

---

## 🛡️ Tus datos: qué sale de tu máquina

Pensado para equipos a los que les importa dónde van sus datos. **Hoy es una elección, no un bloqueo:** tú eliges el motor de cada tarea, y lazarobox no impide usar uno en la nube.

- **IA local de primera:** con Ollama, LM Studio, llama.cpp o vLLM, nada de lo que lee el modelo sale de tu máquina. Los motores en la nube (claude, codex, gemini, opencode) solo se usan si los eliges, y lazarobox distingue siempre un tipo del otro. Por defecto no hay ningún motor asignado.
- **Sin telemetría:** lazarobox no envía datos de uso. Por su cuenta hace pocas llamadas de red: la comprobación de versión en crates.io y, al instalar llama-server, la búsqueda de una compilación más nueva; `[updates] check = false` apaga las dos (ver «Avisos de actualización»), y el modo solo local también. Además, al detectar los motores, si tienes `codex` o `claude` instalados les pide la lista de modelos de tu cuenta, y esa consulta puede conectar con su proveedor (el modo solo local la omite). Solo cuando enlazas Search Console con el cliente de lazarobox, un `GET` a `www.javilazaro.es` que revela tu dirección IP y la versión de lazarobox (cabecera `User-Agent`); nada más. Tras cinco días de uso del chat, si tienes `gh` con sesión iniciada, una consulta con tu `gh` a la API de GitHub para saber si ya diste una estrella al repositorio; la estrella solo se envía si pulsas `g`, y `[notices] star = false` lo apaga, y el modo solo local también (ver «Pedir una estrella»).
- **Herramientas apagadas hasta que las activas:** el modelo solo lee archivos, paneles o Git si activas esa familia de herramientas. Con un motor en la nube, leer un archivo, un diff o la lista de paneles pide permiso antes; leer la pantalla de un panel o ejecutar un comando lo pide siempre, con cualquier motor. Los secretos conocidos (claves `sk-…`, `Bearer …`) se redactan en lo que devuelven las herramientas.
- **CLIs en la jaula:** codex y gemini solo se lanzan dentro de la jaula (Landlock en Linux, Seatbelt en macOS). claude la usa cuando está disponible y avisa una vez cuando corre sin ella.
- **Modo solo local (`[ai] local_only = true`):** una elección que haces en la fila **Local only** de la pestaña Models (`Ctrl+Space m`) o editando `config.toml`, no un bloqueo: solo tú lo activas o lo desactivas, y una política de sistema que lo bloquee está planificada ([#659](https://github.com/pichu2707/lazarobox-shell/issues/659)). Mientras está activo, cada tarea (chat, compactación, `Prefix s`, el orquestador y sus trabajadores, reanudar una ejecución) rechaza los motores en la nube (claude, codex, gemini, opencode) y los modelos en la nube de Ollama (un nombre que termina en `-cloud` o con la etiqueta `cloud`, o un modelo que el daemon de Ollama lista como ejecutado en un host remoto, lo que también atrapa un modelo en la nube copiado con otro nombre, pero solo cuando el daemon envía el campo `remote_host` en su lista de modelos; un daemon que no lo envía se queda solo con la regla del nombre) y lo dice; el selector de modelos de Ollama los oculta; nunca elige otro motor ni cambia tus asignaciones. La barra de estado empieza su lado derecho con `local only · `. Un valor que no sea `true` ni `false` cuenta como `true`, y también un `config.toml` que no se puede interpretar pero menciona `local_only`; ambos se avisan al arrancar, así que un error de escritura nunca abre la nube. Una clave `local_only` fuera de `[ai]` se avisa y no hace nada, y un archivo de configuración que no se puede leer en absoluto (un error de permisos, por ejemplo) arranca con el modo desactivado. «Local» es un motor que responde en `127.0.0.1`; un puerto que reenvías a otra máquina sigue contando como local, y esa decisión es tuya. También apaga las llamadas que empiezan solas o que inicia un modelo: la comprobación de versión y la búsqueda de una compilación más nueva de llama-server (como si `[updates] check = false`, sin reescribirlo), las listas de modelos que la detección pide a `codex` y `claude` (su versión se sigue leyendo) y las herramientas de lectura de GitHub (no se ofrecen, y `/github` dice `GitHub tools are off while local only is on`; `[ai.tools] github` conserva su valor). Las llamadas que inicias tú siguen: el panel de instalación de la actualización, la búsqueda, las descargas y el token de Hugging Face, la biblioteca de Ollama y `ollama pull`, el asistente de instalación de llama-server, el formulario de Feedback y abrir enlaces. Tus servidores MCP propios no arrancan salvo que su entrada diga `local = true` (ver [Tus propios servidores MCP](#tus-propios-servidores-mcp-aimcpservers)); cada servidor que se queda fuera se nombra en un aviso. Guardar el modo como activado desde el menú también detiene el trabajo en la nube que ya corre (turnos de chat, compactaciones y workers en motores rechazados; la pestaña Models, más abajo, lista las líneas de transcripción), y desactivarlo no reinicia nada. Se lee desde la 1.42.0; una versión desde la 1.11.0 hasta esa avisa `config: unknown key: ai.local_only` y no lo aplica, y las anteriores lo ignoran sin avisar.
- **El modelo adecuado para cada tarea:** cada tarea (chat, resúmenes, orquestador) puede tener su propio motor y modelo, locales o comerciales, y se cambian desde el menú.

**Planificado, todavía no disponible:**

- una política de motor por proyecto, «solo local» o «nube permitida» ([#658](https://github.com/pichu2707/lazarobox-shell/issues/658));
- ajustes que un administrador puede bloquear para que el usuario no los cambie ([#659](https://github.com/pichu2707/lazarobox-shell/issues/659));
- sincronización de equipo con la nube de tu empresa ([#570](https://github.com/pichu2707/lazarobox-shell/issues/570)).

---

## 🎨 Identidad Visual (`lazarobox-theme`)

Inspirado en la paleta de colores de lazarobox (tonos oscuros suavizados con acentos cian/turquesa):

| Elemento                       | Código HEX            | Descripción                                                   |
| :----------------------------- | :-------------------- | :------------------------------------------------------------ |
| **Fondo Principal**            | `#181E24`             | Azul/Gris oscuro profundo para reducir fatiga visual          |
| **Contenedores y Paneles**     | `#202831`             | Gris oscuro de contraste y elevación                            |
| **Acento Primario / Prompt**   | `#00E5FF` / `#89DCEB` | Cian / Turquesa para comandos, cursor y marca                 |
| **Acento IA / MCP**            | `#CBA6F7`             | Violeta / Púrpura para llamadas a modelos y herramientas      |
| **Métricas: Éxito / Subida**   | `#A6E3A1`             | Verde salvia suave para conversiones y mejoras SEO            |
| **Métricas: Alerta / Warning** | `#FAB387`             | Naranja cálido para alertas de rendimiento o mantenimiento    |
| **Métricas: Error / Caída**    | `#F38BA8`             | Coral / Rojo sobrio para caídas SERP o errores de compilación |

### Tus propios colores (`[theme]`)

La paleta de arriba es la de por defecto. Para cambiar un color, pon su papel en `config.toml` como `#RRGGBB`; un papel que no pongas conserva su valor por defecto:

```toml
[theme]
primary = "#00E5FF"
error = "#F38BA8"
```

| Clave        | Por defecto | Dónde se usa                                        |
| :----------- | :---------- | :-------------------------------------------------- |
| `background` | `#181E24`   | Fondo de las barras y texto sobre bloques de acento |
| `panel`      | `#202831`   | Menús y paneles                                     |
| `primary`    | `#00E5FF`   | Acento principal: vista normal y modo COPY          |
| `info`       | `#89B4FA`   | Menú y lista de enlaces                             |
| `ai`         | `#CBA6F7`   | Chat de IA, modelos y herramientas, modo RESIZE     |
| `success`    | `#A6E3A1`   | Modo TERMINAL y métricas                            |
| `warning`    | `#FAB387`   | Modo PREFIX, ajustes y avisos                       |
| `error`      | `#F38BA8`   | Confirmaciones y errores                            |
| `muted`      | `#6C7086`   | Texto secundario                                    |
| `neutral`    | `#CDD6F4`   | Texto sin acento propio                             |

Los colores se leen al arrancar lazarobox, así que un cambio se aplica en el siguiente arranque. Un valor que no sea `#RRGGBB` deja ese papel con su color por defecto y muestra un aviso al arrancar, por ejemplo `config: theme.primary: expected a color like "#00E5FF"`. `[theme]` solo cambia la interfaz de lazarobox: los colores que imprimen los programas dentro de un panel siguen siendo los suyos.

---

## 📦 Instalación

Desde crates.io. Necesitas Rust (con `cargo`) 1.88 o superior; si no lo tienes, instálalo antes desde <https://rustup.rs>. Después, en una terminal:

```bash
cargo install lazarobox-shell --locked    # instala el binario `lazarobox-shell` en ~/.cargo/bin
```

**Instalar y actualizar con `umask 022`.** Con `umask 002` (el valor por defecto en Ubuntu, Debian y Parrot), `cargo install` deja `~/.cargo/bin` y el binario con permiso de escritura para el grupo (modo 775) y lazarobox desactiva las herramientas del chat: quien pertenezca a ese grupo podría sustituir el programa que las ejecuta. La comprobación es estricta a propósito y no se relaja. Para no volver a verla, instala y actualiza así:

```bash
(umask 022; cargo install lazarobox-shell --locked)
```

Los paréntesis lanzan un subshell: el `umask 022` solo afecta a ese comando y no cambia el `umask` de tu shell. Ten en cuenta que el `umask` solo se aplica a los archivos y carpetas que se crean: si `~/.cargo/bin` ya está en modo 775, hace falta una vez `chmod g-w ~/.cargo/bin` (y `chmod g-w ~/.cargo/bin/lazarobox-shell` si el binario también lo está). Si prefieres no cambiar el `umask`, ejecuta `chmod g-w ~/.cargo/bin ~/.cargo/bin/lazarobox-shell` tras cada actualización. `lazarobox-shell --check-install` dice, sin abrir la interfaz, si las herramientas pueden ejecutarse con esta instalación (sale con 0 si es así y con 1, con el motivo y el comando que lo arregla, si no).

`--locked` compila con las mismas versiones de dependencias que se probaron al publicar (las del `Cargo.lock` del paquete). Sin él, cargo vuelve a resolver cada dependencia a su última versión compatible, lo que casi siempre funciona igual, pero una dependencia recién publicada con un fallo puede romper la compilación.

**Actualizar.** Dentro de lazarobox: abre el menú de configuración, ve a **Updates** y pulsa `Enter`. Se abre una pestaña que descarga y compila la versión nueva (puede tardar unos minutos; deja lazarobox abierto). Cuando diga `Updated to X.Y.Z`, reinicia lazarobox para usarla. Si lazarobox no puede actualizarse solo, lo dice y `Enter` o `y` copia al portapapeles el mismo comando de instalación: pégalo en una terminal. Si tu `umask` es `002`, ejecuta el comando entre paréntesis, `(umask 022; cargo install lazarobox-shell --locked)`, que no cambia el `umask` de tu shell (o el `chmod g-w` de arriba después), porque cada instalación vuelve a crear el binario con permiso de escritura para el grupo. La actualización desde **Updates** ya lo hace por ti: el `cargo install` que lanza lazarobox corre con `umask 022` solo para ese proceso, así que el binario queda en modo 755 aunque tu `umask` sea `002`; si `~/.cargo/bin` ya está en 775, sigue haciendo falta el `chmod g-w ~/.cargo/bin` una vez.

Plataformas y terminales. Una terminal solo se considera soportada cuando tiene un registro de pruebas en [docs/terminals](docs/terminals/README.md):

| Dónde | Estado | Notas |
| :-- | :-- | :-- |
| Linux | Funciona | Es la única plataforma probada a mano. |
| Kitty, zutty | Registrada, funciona | Registros en [docs/terminals](docs/terminals/README.md). |
| Windows Terminal + WSL | Registrada, con salvedades | `Alt+Enter` es pantalla completa y no llega a lazarobox: usa `Ctrl+J`. |
| WezTerm (build de Windows, dominio WSL) | Registrada, con salvedades | La misma salvedad de `Alt+Enter`. La build de Linux no está probada. |
| tmux | Registrada, con salvedades | `Ctrl+B` es el prefijo de tmux y nunca llega a lazarobox: púlsalo dos veces o cambia el prefijo de tmux. Copiar necesita `set -g set-clipboard on`. |
| macOS | Compila y pasa el CI, sin probar a mano | El CI compila lazarobox y pasa todos sus tests en macOS (arm64 e Intel), y prueba el codex real dentro de la jaula Seatbelt, pero nadie ha usado la interfaz a mano en un Mac. |
| Windows nativo (cmd, PowerShell, sin WSL) | Aún no soportado | No compila; el objetivo está en el seguimiento #781. Usa WSL. |
| Otras terminales, consola de Linux, GNU screen | Sin probar | Sin registro: puede funcionar, y nada lo promete. |

- **macOS:** el directorio de trabajo de los paneles se obtiene en Linux mediante `/proc`; en macOS solo se actualiza si el shell emite OSC 7.
- **Windows (WSL):** se usa lazarobox dentro de WSL, en la consola de WSL (por ejemplo Windows Terminal); no hay versión nativa de Windows. `install-desktop` en WSL imprime notas sobre el lanzador: una entrada de usuario puede no aparecer en el menú Inicio de Windows (WSLg), y entonces se arranca desde la consola de WSL.

Desde el código fuente:

```bash
cargo install --path .           # instala lazarobox-shell en ~/.cargo/bin
```

### Lanzador de escritorio

Para abrir lazarobox desde un menú de aplicaciones (rofi, GNOME, KDE…) sin tener una terminal abierta:

```bash
lazarobox-shell install-desktop                       # instala el lanzador "Lazarobox"
lazarobox-shell install-desktop --terminal alacritty  # fuerza una terminal concreta
lazarobox-shell install-desktop --dir ~/proyecto      # el lanzador abre lazarobox en esa carpeta
lazarobox-shell install-desktop --uninstall           # lo quita
```

Funciona con cualquier instalación (`cargo install lazarobox-shell` o desde el código fuente) y con cualquier terminal. El comando escribe `<XDG_DATA_HOME>/applications/lazarobox.desktop` (por defecto `~/.local/share/applications`; `XDG_DATA_HOME` solo se respeta si es una ruta absoluta) y usa rutas absolutas, porque la sesión de escritorio suele no tener `~/.cargo/bin` en el `PATH`. Si el binario se mueve, vuelve a ejecutar el comando.

El lanzador usa el icono `lazarobox`. Como un binario de `cargo install` no trae ficheros aparte, los iconos van incluidos en el binario y `install-desktop` los escribe en el tema hicolor, en `<XDG_DATA_HOME>/icons/hicolor/<tamaño>/apps/lazarobox.png` (256, 128, 48, 32 y 16 píxeles) y `scalable/apps/lazarobox.svg`; `--uninstall` los quita también. Si algún icono no se puede escribir, el lanzador se instala igualmente, el comando lo dice en stderr y termina con error; vuelve a ejecutarlo tras arreglar la causa. Si ya tenías el lanzador instalado, vuelve a ejecutar `install-desktop` para que aparezca el logo.

En WSL, si copias el `.desktop` a `/usr/share/applications` para que WSLg lo muestre en el menú Inicio (con `~/.local/share/applications` no aparece), el icono `lazarobox` se busca ahora en los temas del sistema, no en `~/.local/share/icons`, y no se verá el logo. Copia también los iconos (por ejemplo `sudo cp -r ~/.local/share/icons/hicolor/. /usr/share/icons/hicolor/`). Esto no está probado en WSLg.

La terminal se elige en este orden:

1. `--terminal <cmd>`.
2. La variable `$TERMINAL`.
3. `xdg-terminal-exec`.
4. La primera encontrada en el `PATH`: `kitty`, `ghostty`, `wezterm`, `alacritty`, `foot`, `gnome-terminal`, `konsole`, `xfce4-terminal`, `x-terminal-emulator`.
5. Si no hay ninguna, el lanzador usa `Terminal=true` y el escritorio decide qué terminal abrir.

Para una terminal desconocida se usa `<cmd> -e <lazarobox-shell>` y el comando lo indica en su salida. Solo las terminales con un registro en [docs/terminals](docs/terminals/README.md) cuentan como probadas (hoy, Kitty y zutty, con el registro rellenado el 2026-11-01); en las demás algunas teclas o el portapapeles por OSC 52 pueden no funcionar, y el comando lo avisa al instalar sin negarse nunca a instalar.

Sin `--terminal`, y solo si la entrada y la salida son una terminal (TTY), `install-desktop` pregunta cuál usar: lista las terminales instaladas, marca las que tienen registro, `Enter` mantiene la elección automática de arriba y `Ctrl+D` cancela sin escribir nada. Con `--terminal` o en un script no pregunta. Las rutas con caracteres especiales de la especificación Desktop Entry (espacios, comillas, `$`, `%`…) se rechazan en lugar de escaparse. `scripts/install-desktop.sh` sigue disponible como atajo que llama a este mismo comando.

Con `--dir <carpeta>` el lanzador incluye `Path=<carpeta>` y también `--dir=<carpeta>` en `Exec`, para que la carpeta se respete aunque la terminal ignore `Path=`. La ruta puede ser relativa o empezar por `~`; se resuelve al instalar y debe ser una carpeta que exista (si no, el comando falla con una línea en stderr y no escribe nada). No se admiten espacios al principio o al final de la ruta. Volver a ejecutar `install-desktop` sin `--dir` quita ambas cosas.

### Carpeta de inicio

lazarobox arranca en la primera de estas carpetas:

1. `lazarobox-shell --dir <carpeta>` (absoluta, relativa a donde lo lanzas, o con `~`).
2. `dir` en `[workspace]` de `config.toml` (absoluta o con `~`; una cadena vacía es "sin definir").
3. La carpeta desde la que se lanza.

```toml
[workspace]
dir = "~/proyecto"
```

Si `--dir` o `dir` no son válidos (no existe, no es una carpeta, falta el valor), lazarobox no se cierra ni escribe en stderr: arranca en la carpeta desde la que se lanza y muestra un aviso dentro de la aplicación. Un `--dir` inválido no recurre al valor de `[workspace]`. `--dir` solo se reconoce en el arranque normal y en `install-desktop`.

### Anidamiento

Cada panel de shell define `LAZAROBOX=<pid>` (el pid de la instancia que lo abrió), igual que tmux hace con `$TMUX`, y los programas lanzados desde un panel la heredan. Si ejecutas `lazarobox-shell` dentro de un panel, no arranca: imprime `lazarobox-shell is already running in this terminal; use --force to nest anyway` y sale con código 1, antes de tocar la terminal. Para anidar a propósito usa `lazarobox-shell --force`; ten en cuenta que ambas instancias compartirán la misma tecla de prefijo.

`lazarobox-shell --version` (`-V`) imprime la versión y `lazarobox-shell --help` (`-h`) el uso; ambos salen con código 0 sin tocar la terminal. Una opción o un comando desconocido imprime una línea en stderr (`lazarobox-shell: unknown option '<x>' (try --help)`) y sale con código 2, en lugar de arrancar la interfaz.

### Dónde está la configuración (`config.toml`)

Toda la configuración vive en un solo fichero: `~/.config/lazarobox/config.toml` (o `$XDG_CONFIG_HOME/lazarobox/config.toml` si tienes esa variable). No existe hasta que guardas algo desde el menú (`Ctrl+Espacio m`, `s`); sin él se usan los valores por defecto. Al guardar, la barra de estado dice dónde lo escribió, por ejemplo `saved to ~/.config/lazarobox/config.toml`. El menú solo cambia las claves que edita y conserva el resto del fichero, comentarios incluidos, así que puedes editarlo también a mano; lo que cambies a mano se lee al arrancar lazarobox.

Una clave que lazarobox no conoce dentro de una de sus tablas (`[notices]`, `[statusline]`, `[tabbar]`, `[theme]`, `[updates]`, `[workspace]` y `[ai]` con todas las que cuelgan de ella) se ignora y avisa al arrancar con su ruta completa, por ejemplo `config: unknown key: ai.tols`; así se ven las erratas. El resto del fichero se carga igual y el menú conserva la clave al guardar. Las claves y tablas de la raíz que no son de lazarobox (por ejemplo una tabla `[custom]` tuya) no avisan.

### Al cerrar lazarobox

Al arrancar, lazarobox lanza un vigilante (`lazarobox-shell __watch`, un proceso pequeño en su propia sesión; en Linux `ps` lo muestra como `/proc/self/exe __watch`) que le sobrevive. Cada grupo de procesos que lazarobox arranca (los turnos de claude, codex y gemini, tus servidores MCP, el `llama-server` gestionado y las comprobaciones cortas, como `--version`) se apunta en él, y se borra cuando lazarobox lo recoge. Cuando lazarobox termina, sea como sea (al salir, si se cae, con `kill -9` o al cerrar la pestaña de la terminal; en Linux y en macOS), el vigilante manda `SIGHUP` y `SIGTERM` a los grupos que quedan apuntados, les da 3 s, manda `SIGKILL` a lo que siga vivo y sale.

- **Al salir, lazarobox hace lo mismo él mismo, con suavidad:** en cuanto te devuelve la pantalla manda `SIGHUP` y `SIGTERM` a todo lo que lanzó y solo manda `SIGKILL` a lo que siga en marcha 2 s después, mientras guarda el historial y la memoria. Un programa que termina al recibir la señal no espera nada más; lo que dejó detrás (sus hijos) recibe entonces `SIGKILL`. Un turno que sigue escribiendo su respuesta no se corta antes de esos 2 s. Si cierras la pestaña o matan a lazarobox a mitad de la salida, el vigilante repite la misma secuencia, y ahí también los hijos que dejó un programa tienen esos segundos para terminar.
- Solo toca un grupo si su proceso líder sigue siendo el que se apuntó (misma hora de arranque) o ya no tiene líder: un pid reutilizado por otro programa nunca recibe la señal.
- `engram serve` no se apunta nunca: es tu servidor de memoria, lo comparten otras herramientas y sigue en marcha a propósito.
- Los shells de los paneles no pasan por el vigilante: al cerrarse la terminal de lazarobox reciben `SIGHUP`, como en cualquier terminal. Lo que lanzaste en un panel (`npm run dev &`, `nohup`, `disown`) sigue su curso como en cualquier terminal, pero lazarobox te avisa:
  - la pregunta de salida lo nombra: `Quit? still running: sleep 77, npm run dev (y/n)` (como mucho tres, y `+N more` para el resto; si la barra es estrecha, solo cuántos). También nombra `llama-server (shared)` si el llama-server gestionado que arrancó está respondiendo a otro lazarobox (ver «llama.cpp gestionado»);
  - al salir, con la pregunta o con `exit` en el último panel, lo escribe en tu terminal en cuanto te la devuelve, con su grupo de procesos para que puedas pararlo (`kill -- -<grupo>`).
  - Cuenta también lo de un panel que ya cerraste. Un programa que salió de la sesión del panel (`setsid`) no se nombra.
- Si el vigilante no puede arrancar, lazarobox funciona igual que antes: al salir para lo que lanzó, pero una caída puede dejarlo en marcha.

---

## 🔒 Estabilidad y compatibilidad (1.0)

Desde la 1.0, lazarobox sigue [SemVer](https://semver.org): **un cambio que rompe algo de la tabla «Congelado» exige una versión mayor** (2.0). Las versiones menores añaden funciones sin romper nada y las de parche corrigen fallos. La 1.0 es solo para **Linux**; macOS sigue sin estar soportado oficialmente (ver «Plataformas y terminales»).

| Congelado desde la 1.0 | Qué se promete |
| :--- | :--- |
| `config.toml` | Los nombres de las tablas y de las claves, y los valores que cada una admite. Los nombres actuales son los definitivos: `[tabbar] position`, `[ai] notify` y `[workspace] dir` (donde `true` y `false` siguen siendo alias de `"auto"` y `"off"`). Una versión menor puede añadir claves o valores nuevos; ninguna clave existente cambia de nombre, de significado ni deja de admitir un valor. |
| `chat.db` | El formato del historial (hoy, esquema 3, en `$XDG_DATA_HOME/lazarobox/chat.db`). Una versión nueva abre un `chat.db` antiguo y lo migra hacia delante, nunca hacia atrás. Un `chat.db` **más nuevo** que el lazarobox que lo abre se rechaza sin tocarlo: el historial queda no disponible (`history unavailable: store schema N is newer than this build`) y el archivo no se modifica, de modo que al volver a actualizar sigue ahí. La migración del esquema 2 al 3 es automática: al abrir un `chat.db` anterior se reconstruyen las tablas en una sola transacción, se conservan las filas y se compacta el archivo (`VACUUM`). Se puede subir de versión sin perder el historial; para bajar, el historial queda inaccesible hasta volver a subir. |
| Línea de órdenes | Las opciones y subórdenes públicas: `install-desktop` (con `--terminal` y `--uninstall`), `--force`, `--check-install`, `--version` / `-V`, `--help` / `-h` y `--dir <carpeta>` / `--dir=<carpeta>` (ver «Lanzador de escritorio» y «Anidamiento»). Quitar o cambiar su significado exige una versión mayor. |
| Teclas | El prefijo `Ctrl+Espacio` y las teclas de la referencia de la sección «Teclas». El prefijo **no es configurable**. La tecla `?` tras el prefijo está **reservada** para el futuro visor de órdenes. |

| No forma parte de la promesa | Por qué |
| :--- | :--- |
| Subórdenes internas `__*` (`__jail-exec`, `__mcp-serve`, `__watch`) | Las lanza lazarobox sobre sí mismo; no se invocan a mano y pueden cambiar en cualquier versión. |
| El texto de los registros, de los avisos y de los mensajes de error | Pueden reformularse en una versión menor. No dependas de ellos en un script. |
| La disposición de la interfaz (barras, colores, textos de las filas, ayudas de la barra de estado) | Puede cambiar en una versión menor. Lo que no cambia es qué hace cada tecla de la referencia. |

**Actualizar a la 1.0.** Se hace como cualquier otra versión: `cargo install lazarobox-shell --locked` (o la fila **Updates** del menú). No hace falta tocar `config.toml` ni borrar `chat.db`: la primera vez que se abre, un `chat.db` anterior se migra solo. Antes de actualizar puedes copiar `~/.local/share/lazarobox/chat.db` si quieres poder volver a una versión anterior con el historial exacto de ese momento; sin copia, volver atrás deja el historial no disponible hasta que vuelvas a actualizar.

---

## ⌨️ Teclas: el prefijo `Ctrl+Espacio`

Todo lo que no es escribir en un panel empieza por el prefijo `Ctrl+Espacio`; luego se pulsa la tecla, o el grupo y la tecla (por ejemplo `w` y `v`). Mientras el prefijo espera, la barra de estado muestra las teclas posibles. `Esc` o una tecla sin asignar lo cancelan sin escribir nada.

| Tecla tras `Ctrl+Espacio` | Acción                                                              |
| :------------------------ | :------------------------------------------------------------------ |
| `h` `j` `k` `l`           | Mueve el foco a la izquierda, abajo, arriba o derecha               |
| `w` `v` / `w` `h`         | Divide el panel a la derecha / abajo                                |
| `w` `q`                   | Cierra el panel (pide confirmación)                                 |
| `w` `r`                   | Modo RESIZE: `h` `j` `k` `l` mueven el borde, `Esc` sale             |
| `w` `z`                   | Amplía el panel o lo devuelve a su tamaño                           |
| `t` `n` / `t` `c`         | Pestaña nueva / cierra la pestaña (pide confirmación)               |
| `g` `b` / `g` `B`         | Pestaña siguiente / anterior                                        |
| `b` `1`…`b` `9`           | Va a la pestaña N                                                   |
| `[`                       | Modo COPY (ver [Modo COPY](#-modo-copy))                            |
| `m`                       | Abre el menú                                                        |
| `c`                       | Abre un chat de IA                                                  |
| `n` / `o` / `s` / `T`     | En un chat: nota, bloque de memoria, resumen, etiquetas             |
| `e` / `a`                 | En un chat: escribir su bloque de código en un panel, modo de aprobación |
| `q`                       | Sale de lazarobox (pide confirmación)                               |
| `W`                       | En un chat con el orquestador: abre la transcripción del worker seleccionado |
| `r` `r` / `r` `d`         | En un chat con el orquestador: retoma / descarta la ejecución interrumpida (ver [Orquestador de agentes](#orquestador-de-agentes-experimental)) |
| `?`                       | Reservada para el futuro visor de órdenes; hoy no hace nada          |
| `Ctrl+Espacio`            | Manda el propio prefijo al programa (un byte NUL)                   |
| `Ctrl+]` (alias)          | Hace lo mismo que `Ctrl+Espacio`; dos veces mandan al programa el byte 0x1D |

**Alias `Ctrl+]`.** Si tu terminal se traga `Ctrl+Espacio`, usa `Ctrl+]` (o `Ctrl+5`, que muchas terminales mandan como el mismo byte) como prefijo: todo el árbol de teclas de arriba funciona igual. Consecuencia: **una sola pulsación de `Ctrl+]` o `Ctrl+5` ya no llega al programa del panel**; hacen falta dos (`Ctrl+]` `Ctrl+]` manda 0x1D). Afecta al salto de etiquetas de vim y al escape de telnet.

**Comprobación del prefijo.** La primera vez que arranca en una terminal, lazarobox espera hasta 10 s a que pulses `Ctrl+Espacio` y guarda el resultado por terminal; si no llega, avisa de que uses `Ctrl+]`. Escribir con normalidad no cuenta ni se bloquea. `lazarobox-shell --check-prefix` repite la comprobación. La fila guardada lleva el nombre de la terminal: `TERM_PROGRAM` si está definida (dentro de tmux la fila es `tmux (kitty)`, `tmux (WezTerm)` y así, con el nombre de la terminal exterior cuando se puede encontrar, si no `tmux` a secas; se fija al arrancar y las variables pueden nombrar la primera terminal que se conectó), si no Windows Terminal, kitty, WezTerm, Alacritty, Konsole o VTE cuando su propia variable está definida, y para un `TERM=xterm-256color` genérico el nombre del proceso de la terminal cuando se puede encontrar en local (por ejemplo `xterm-256color (zutty)`; se lee de `/proc` en Linux, no por ssh). Dentro de tmux, `Ctrl+B` es el prefijo de tmux, no el de lazarobox: ver [docs/terminals](docs/terminals/README.md).

**Teclas mantenidas.** La mayoría de terminales manda una tecla mantenida como pulsaciones repetidas. Por eso, la misma tecla otra vez antes de 500 ms cuenta como la misma pulsación mantenida: en el menú, las confirmaciones y el chat una tecla que decide (guardar, cancelar, enviar, copiar, aprobar o rechazar) actúa **una sola vez**, y la que cerró el menú, una confirmación o RESIZE no llega al panel de debajo. Escribir y moverse funcionan igual que siempre. Si quieres pulsar a propósito la misma tecla de decisión dos veces, deja una pausa de medio segundo.

**Backspace que llega como `Ctrl+H`.** Algunas terminales mandan `^H` para Backspace. En los campos de texto (el mensaje del chat, las notas, el resumen, las etiquetas y los campos del menú) `Ctrl+H` borra como Backspace; un panel de shell recibe el byte tal cual.

### Referencia de teclas por vista

Esta sección y la tabla del prefijo de arriba son la **referencia única** de teclas; las demás secciones del README la enlazan en lugar de repetirla. El prefijo `Ctrl+Espacio` y su alias `Ctrl+]` **no se pueden configurar**. Salvo que se diga otra cosa, las teclas se pulsan sin modificadores (`y` es la minúscula; `Y` no cuenta).

**Chat, conversación**

| Tecla | Acción |
| :--- | :--- |
| `Enter` | Envía el mensaje. Con una respuesta en curso, el mensaje espera debajo como `queued › …` y se envía cuando la respuesta acaba; en una respuesta de Ollama o llama.cpp con herramientas, o en una de claude con herramientas, llega antes al modelo, en la siguiente pausa entre llamadas a herramientas, y aparece como tu mensaje en ese punto de la conversación. Con claude, lazarobox le entrega el mensaje solo cuando claude empieza una llamada a una herramienta (hasta entonces `↑` todavía puede recuperarlo); uno puesto en cola durante la respuesta final de claude, o que claude no tomó antes de que acabara la respuesta, se envía cuando la respuesta acaba. Varios mensajes en cola van juntos como uno, separados por una línea en blanco, hasta 8000 caracteres en total (si no: `queue full: wait for the answer or press Esc`). Con el orquestador, sustituye a la continuación prevista de la ejecución |
| `↑` | Con la caja del mensaje vacía: recupera el último mensaje en cola para editarlo (`Enter` lo vuelve a poner en cola, `Ctrl+U` lo descarta) |
| `Alt+Enter` / `Ctrl+J` | Salto de línea en el mensaje |
| `Ctrl+U` | Borra el mensaje |
| `Esc` / `Ctrl+C` | Cancela la respuesta en curso y devuelve los mensajes en cola a la caja del mensaje (si no caben junto a tu borrador, siguen en cola); sin respuesta en curso no hacen nada |
| `Ctrl+R` | Muestra u oculta el último bloque de razonamiento del modelo |
| `Ctrl+Y` / `Ctrl+B` | Copia la última respuesta / su último bloque de código (OSC 52) |
| `PageUp` / `PageDown` | Desplaza la conversación |
| `Ctrl+G` | Abre la revisión de un lote huérfano (insignia `orphan N · Ctrl+G`) |
| `Ctrl+O` | Con el orquestador activado en el menú: activa o desactiva ORCH en este panel (ver [Orquestador de agentes](#orquestador-de-agentes-experimental)) |
| `Alt+↓` / `Alt+↑` | Con el orquestador activado: selecciona el siguiente / anterior worker en marcha. Con un worker seleccionado, el primer `Ctrl+C` cancela solo ese worker y el siguiente cancela la ejecución |
| `←` `→` `Home` `End` `Backspace` `Delete` | Editan el mensaje (`Ctrl+H` borra como `Backspace`) |

**Aprobación de una herramienta o de un comando** (incluida la confirmación de `Ctrl+Espacio` `e`). Mientras espera, el resto de teclas no hacen nada. Un aviso recién abierto no acepta aún `y`, `n` ni `Esc` (por si la tecla era para el mensaje); `Ctrl+C` funciona siempre.

| Tecla | Acción |
| :--- | :--- |
| `y` | Aprueba |
| `n` / `Esc` | Rechaza |
| `p` | En un comando, pasa al siguiente panel de shell como destino (da la vuelta al llegar al último) |
| `Ctrl+C` | Rechaza y cancela la respuesta en curso |

**Revisión de un lote o de un commit**

La primera fila de la revisión empieza por la carpeta del chat (`~` para `$HOME`; si es larga se corta por delante y conserva el final), así que ves dónde se escribirá antes de pulsar `y`. La carpeta solo ocupa el sitio que deja el contador: si queda menos de 8 columnas se omite, y nunca desplaza el retardo ni el estado de `y`.

| Tecla | Acción |
| :--- | :--- |
| `↑` `k` / `↓` `j` | Desplaza una fila |
| `PageUp` / `PageDown` / `Home` / `End` | Desplaza por páginas / al principio / al final |
| `y` | Aprueba, solo cuando has visto el lote entero y ha pasado el retardo. Si pulsas `y` con líneas sin ver, no aprueba: el contador avisa 2 s de cuántas faltan (`y needs every line seen: N left, scroll ↓`) |
| `n` / `Esc` | Rechaza, tras el mismo retardo (en el acto si el lote no se puede revisar) |
| `a` | En modo `run`, en un lote que propuso tu propio chat: aprueba como `y` y activa la aplicación automática (ver el modo `run`). En otro caso dice `a works only for this chat's own batch in run mode` |
| `Enter` | Aprueba como `y`, solo en la revisión de un lote (una revisión de commit o de pantalla lo ignora); nunca activa la aplicación automática |
| `Ctrl+C` | Rechaza y cancela la respuesta en curso |

**Lista de conversaciones**

| Tecla | Acción |
| :--- | :--- |
| `j` `↓` / `k` `↑` | Mueve la selección |
| `Enter` | Retoma la conversación: carga el historial completo y sigue en la misma, con su perfil guardado |
| `n` / `Esc` | Empieza una conversación nueva |
| `a` | Alterna entre las conversaciones del proyecto y las de todos los proyectos |
| `Supr`, luego `Enter` | Borra la conversación; cualquier otra tecla cancela. Ninguna letra abre ni confirma el borrado, así que escribir nada más abrir el chat no borra nada. Si hay notas en engram que se pueden borrar, la pregunta ofrece también `Tab` (borra la conversación y después sus notas; ver «Memoria del proyecto (engram)») |
| `t` | Edita las etiquetas de la fila |

**Selector de carpeta del chat** (al abrir un chat con carpeta amplia o desconocida, o al reanudar una conversación sin carpeta usable). Ninguna tecla llega al mensaje mientras está abierto; una tecla mantenida edita pero nunca decide, salvo `Esc`, que cancela también si se mantiene.

| Tecla | Acción |
| :--- | :--- |
| `↑` / `↓` | Mueve la fila marcada |
| Texto, `Backspace`, `Delete`, `←` `→` `Home` `End`, `Ctrl+U` | Editan la ruta (`~` y `~/…` valen; una ruta relativa parte de la carpeta que el chat tendría) |
| `Tab` | Completa nombres de carpeta. No hace nada mientras aún se buscan candidatos (`still looking for folders`) ni si se mantiene pulsada |
| `Enter` | Abre la ruta escrita (gana a la fila) o, con el campo vacío, la fila marcada |
| `Esc` | Se queda con la carpeta actual y deja la línea `chat folder is …; use /cd <folder> to change it` |

**Confirmación de `/cd`** (aparece al enviar un mensaje `/cd <carpeta>`; `Tab` en esa línea completa la ruta).

| Tecla | Acción |
| :--- | :--- |
| `y` | Comprueba la carpeta una última vez y la cambia (aún puede rechazarla); una `y` mantenida nunca confirma |
| Mientras se comprueba la carpeta (tras `y`) | Solo `Esc` cancela; las demás teclas no hacen nada |
| `n` / `Esc` | Cancelan, también si se mantienen |
| Cualquier otra | Cancela, salvo que sea una tecla mantenida (el `Enter` que envió `/cd` cuenta como mantenido 500 ms) |

**Editores del chat**

| Editor | Teclas |
| :--- | :--- |
| Etiquetas (`Ctrl+Espacio` `T`, o `t` en la lista) | Una línea separada por comas. `Enter` guarda, `Esc` descarta, `Ctrl+U` borra la línea |
| Nota (`Ctrl+Espacio` `n`) | `Tab` / `Shift+Tab` cambian de campo; en el campo de categoría, `←` `→` la cambian. `Enter` guarda desde el título y añade una línea en el contenido; `Ctrl+S` guarda; `Esc` cierra sin guardar |
| Resumen (`Ctrl+Espacio` `s`) | `Enter` añade una línea; `Ctrl+S` aprueba (también en la segunda pasada de ocultación de secretos); `Esc` descarta |
| Oferta de `engram serve` | Con el mensaje vacío: `y` la acepta; `n` / `Esc` la dejan para después. Cualquier otra tecla se escribe en el mensaje |

En los editores de nota y de resumen, `↑` `↓` mueven el cursor entre líneas del contenido; `Ctrl+C` nunca sale de lazarobox.

**Menú** (`Ctrl+Espacio` `m`)

| Tecla | Acción |
| :--- | :--- |
| `Tab` / `Shift+Tab` | Pestaña siguiente / anterior |
| `1`…`5` | Va a la pestaña con ese número: `1` Settings, `2` Models, `3` Tools, `4` Connectors, `5` Chat |
| `j` `↓` / `k` `↑` | Fila siguiente / anterior |
| `l` `→` `Espacio` / `h` `←` | Valor siguiente / anterior de la fila (`Enter` también avanza al siguiente) |
| `s` | Guarda en `config.toml` (`Enter` nunca guarda ni cierra el menú) |
| `Enter` | En filas con acción: abre el selector de IA, actualiza (**Updates**), abre el formulario (**Feedback**) o pide el token (Hugging Face) |
| `r` | En **Updates**, comprueba ahora; en las filas de IA, vuelve a detectar los motores y modelos |
| `t` | En **Notify** y **Sound**, comprueba y lanza un aviso de prueba |
| `d` | En la fila de la cuenta de Hugging Face, olvida el token; en la lista de modelos de ollama, sobre un modelo descargado, pide confirmación para borrarlo |
| `Esc` | Ver «`Esc` según la vista» |

**Modo COPY** (`Ctrl+Espacio` `[`)

| Tecla | Acción |
| :--- | :--- |
| `h` `j` `k` `l` | Mueve el cursor |
| `0` / `$` | Inicio / final de la línea |
| `gg` / `G` | Primera / última línea |
| `Ctrl+D` / `Ctrl+U` | Media página abajo / arriba |
| `v` / `V` | Empieza la selección por caracteres / por líneas |
| `y` | Copia la selección (OSC 52) y sale |
| `Esc` | Limpia la selección; sin selección, sale |
| `q` / `i` | Salen (en un panel de chat, `i` no hace nada) |
| `Ctrl+Y` / `Ctrl+B` | Solo en el chat: copian la última respuesta / su último bloque de código sin salir |

**Modo RESIZE** (`Ctrl+Espacio` `w` `r`): `h` `j` `k` `l` mueven el borde del panel una celda; `Esc` sale. Cualquier otra tecla, incluido `Ctrl+Espacio`, se ignora y el modo sigue.

**Confirmaciones** (salir, cerrar panel, cerrar pestaña): solo `y` confirma. `n`, `Esc`, `Y` o cualquier otra tecla la rechazan.

**`Esc` según la vista.** No significa lo mismo en todas partes; así queda en la 1.0:

| Vista | `Esc` |
| :--- | :--- |
| Panel de shell | Llega al programa (byte `0x1b`) |
| Prefijo o grupo pendiente | Cancela, sin escribir nada |
| Confirmaciones de salir, cerrar panel y cerrar pestaña | Rechaza, como cualquier tecla que no sea `y` |
| RESIZE | Sale |
| COPY (shell y chat) | Limpia la selección; sin selección, sale |
| Menú, nivel superior | Cancela: descarta lo no guardado y cierra el menú |
| Menú: selector de tarea, asistente de instalación, pantallas de Hugging Face | Vuelve un nivel (desde la lista de populares de Hugging Face, al campo de búsqueda) |
| Menú: campo del token de Hugging Face | Cierra el campo; una comprobación en curso se cancela y no se guarda nada |
| Menú: formulario de Feedback | Lo cierra, de vuelta a su fila (también tras enviar) |
| Chat, conversación | Cancela la respuesta en curso; sin ella, no hace nada |
| Chat, aprobación de herramienta y confirmación de `Ctrl+Espacio` `e` | Rechaza, cuando el aviso ya acepta respuesta |
| Chat, revisión de un lote o de un commit | Rechaza, pasado el retardo (un lote huérfano se descarta) |
| Chat, oferta de `engram serve` | Para después, como `n` |
| Chat, lista de conversaciones | Empieza una conversación nueva, como `n` |
| Chat, editor de etiquetas y borrador de resumen | Descarta la edición |
| Chat, editor de notas | Lo cierra sin guardar |

Una `Esc` mantenida actúa una sola vez en todas estas vistas salvo en un panel de shell.

---

## 📋 Modo COPY

Con `Ctrl+Espacio` y `[` se entra en modo COPY. Mueve el cursor con `h` `j` `k` `l`, selecciona con `v` (caracteres) o `V` (líneas completas) y copia con `y`: el texto llega al portapapeles del sistema mediante OSC 52 y se vuelve a TERMINAL. `Esc` limpia la selección (y una segunda pulsación sale). Las selecciones de más de 75 000 bytes no se copian.

En un panel de chat de IA funciona igual y copia texto limpio: sin los prefijos de dibujo (`›`, `┊`, `•` y la sangría), con las líneas partidas por el ancho unidas de nuevo y sin las pistas de teclas. Dentro del modo COPY del chat, `Ctrl+Y` copia la última respuesta y `Ctrl+B` su último bloque de código, sin salir del modo.

![Modo COPY: seleccionar líneas con V y copiarlas con y en un panel de shell](docs/assets/copy-mode.gif)

**Cadena de copia.** Al copiar, lazarobox manda siempre OSC 52 a la terminal y, además, usa una herramienta local si la encuentra: `wl-copy` (Wayland), `xclip` o `xsel` (X11) y, en WSL, `powershell.exe` con `Set-Clipboard`, o `clip.exe` si no está. `powershell.exe` recibe el texto en UTF-8 y lo guarda exacto, sin el `<feff>` que `clip.exe` dejaba al pegar; los saltos de línea pasan a `\r\n`, como hacía `clip.exe`. `clip.exe` solo recibe la marca de orden de bytes cuando el texto no es ASCII, porque sin ella confunde los textos cortos. Por SSH no se usa ninguna herramienta local, porque el portapapeles que importa es el de tu máquina. El aviso dice lo que pasó de verdad: `Copied (xclip)` si la herramienta terminó bien; `xclip failed; sent via OSC 52 (...)` si falló; y `No paste? Install wl-copy or xclip (OSC 52 sent)` si solo se mandó OSC 52, porque nada confirma que haya llegado. Una selección demasiado grande para OSC 52 solo se copia con una herramienta local, y si esta falla lo dice.

Dentro de tmux, OSC 52 necesita `set -g set-clipboard on` en `tmux.conf`; con el `set-clipboard external` por defecto de tmux, este lo descarta y no se copia nada; el aviso de copia dice entonces `No paste? In tmux, set -g set-clipboard on (OSC 52 sent)` (ver [docs/terminals](docs/terminals/README.md)).

---

## 🖱️ Desplazamiento (scroll)

- **Rueda del ratón:** desplaza el panel que queda bajo el puntero, sin cambiar el foco. En un panel de shell recorre el historial (3 líneas por paso); en `less`, `man` o `vim` la rueda llega a la aplicación; en el chat de IA desplaza la conversación. Cualquier tecla pulsada en el panel (o un pegado) vuelve a la pantalla en vivo.
- **Enlaces:** un clic sobre un enlace `https://` o `http://` que se vea en un panel o en el chat lo abre en el navegador, también en direcciones locales como `http://localhost:3000`. Se abre al soltar el botón sobre la misma celda, así que arrastrar no abre nada. Un enlace partido en varias filas se abre entero. Si no hay navegador, se copia y un aviso lo dice. También funcionan los enlaces que una CLI de IA como Claude Code dibuja con otro texto, por ejemplo un icono `⧉` (enlaces OSC 8): el primer clic muestra adónde lleva el enlace (`Link to <url>: click it again to open it`) y un segundo clic sobre él lo abre.
- **Enlaces con el teclado:** `Ctrl+Espacio` y `u` lista los enlaces que se ven en el panel enfocado, también con `mouse` desactivado; un enlace dibujado con otro texto aparece con su URL. `1`…`9` y luego letras abren cada fila, `Enter` abre la seleccionada, `y` la copia, `j`/`k` mueven la selección y `Esc` cierra.
- **Selección nativa:** con la captura del ratón activa, mantén pulsado un modificador mientras arrastras para seleccionar texto con la terminal: `Shift` en Kitty y en la mayoría de terminales de Linux, `Option` en Terminal e iTerm2 de macOS.
- **Modo COPY:** `Ctrl+Espacio` y `[` funciona en paneles de shell y de chat. Se mueve con `j`/`k` (línea), `Ctrl+u`/`Ctrl+d` (media página), `gg` (inicio) y `G` (final); `Esc` o `q` sale. `v`, `V` e `y` seleccionan y copian (ver [Modo COPY](#-modo-copy)).
- **Indicador `[+N]`:** un panel desplazado muestra en su esquina superior derecha cuántas líneas quedan por debajo; la línea de estado indica la posición (`↑N/total`) del panel enfocado.
- **Desactivar la captura:** `mouse = false` en `config.toml` (o la fila `Mouse` de la sección Settings del menú `Ctrl+Espacio m`) deja la rueda y la selección a la terminal. Por defecto está activada.

---

## ⚙️ Menú: sección Settings

`Ctrl+Espacio` y `m` abre el menú. Con la sección de IA, el menú se divide en cinco pestañas, **Settings**, **Models**, **Tools**, **Connectors** y **Chat**, que se cambian con `Tab` y `Shift+Tab` o saltando con `1`…`5` (los números son fijos: `4` es siempre Connectors). **Connectors** no se muestra hasta que tenga filas, así que `Tab` la salta y `4` avisa en el pie de que aún no hay conectores; sin la sección de IA solo existe **Settings** y `2`…`5` avisan de que la sección de IA no está disponible. Un número fuera de `1`…`5` avisa con `Tabs are 1-5` y `Tab` con una sola pestaña avisa con `No other tabs`; el aviso desaparece con la siguiente tecla. `j`/`k` se mueven y dan la vuelta dentro de la pestaña activa, y cada pestaña recuerda su fila. Al abrir el menú siempre empieza en **Settings**. El aviso de actualización solo se muestra en esa pestaña, y su etiqueta lleva un `*` mientras haya una actualización pendiente. Dentro de un selector, del campo `custom…` o de la advertencia de privacidad, `Tab` y los números no cambian de pestaña (en los campos de texto, un número se escribe como cualquier otro carácter). Su sección **Settings** tiene, en este orden:

| Fila | Qué hace | Clave en `config.toml` |
| ---- | -------- | ---------------------- |
| `Statusline position` | Barra de estado arriba o abajo (`h`/`l`) | `[statusline] position` |
| `Tab bar position` | Barra de pestañas arriba o abajo | `[tabbar] position` |
| `Mouse` | Captura del ratón | `mouse` |
| `Build jobs` | Compilaciones en paralelo de los paneles nuevos y de `run_command` en el chat: `auto` o de `1` al número de núcleos (ver abajo) | `[build] jobs` |
| `Notify` | Aviso al terminar una respuesta del chat (`off`, `auto`, `desktop`, `bell`); `t` lo prueba | `[ai] notify` |
| `Sound` | Sonido propio del aviso; `t` lo prueba | `[ai] notify_sound` |
| `llama-server idle` | Minutos sin uso tras los que se para el llama-server gestionado: `5 min`, `15 min`, `30 min` o `never` | `[ai.servers.llamacpp] idle_minutes` |
| `Usage (alpha)` | Abre la vista de uso de IA: línea de uso, segmento de la barra de estado y facturación de claude, codex y gemini (ver «Uso de IA»); muestra `line on · bar on` | `[ai.usage]`, `[ai.usage.billing]` |
| `Updates` | Versión en ejecución y actualización disponible (ver abajo) | `[updates] check` (solo en el fichero) |
| `Feedback` | Abre el formulario para informar de un fallo o proponer una idea (ver abajo) | — |

`Notify` y `Sound` antes estaban en la sección **AI**; solo cambian de sitio, y sus claves y su comportamiento siguen igual.

**`Build jobs`.** Cada panel de shell nuevo recibe `CARGO_BUILD_JOBS` y `CMAKE_BUILD_PARALLEL_LEVEL` con el número de compilaciones que `cargo` y CMake pueden lanzar a la vez. Por defecto ambos usan un trabajo por núcleo y no miran la memoria, así que una máquina con muchos núcleos y poca RAM se queda sin memoria en una compilación completa. Con `auto` (por defecto), lazarobox usa el menor entre los núcleos y la RAM dividida entre 2 GiB, y nunca menos de 1. La fila muestra lo que sale en esta máquina, por ejemplo `auto (3)` con 16 núcleos y 7,6 GB. Desde `auto`, `l` va a `1, 2, …` hasta los núcleos y `h` salta directamente al máximo: sirve para dejar una compilación larga trabajando o para bajarlo mientras haces otras cosas. En `config.toml`:

```toml
[build]
jobs = "auto"   # o un número, por ejemplo jobs = 4
```

- El cambio vale para los paneles que se abran después; un panel ya abierto conserva su valor (`export CARGO_BUILD_JOBS=…` en él lo cambia a mano).
- Si tu `~/.zshrc` (o `~/.bashrc`) exporta alguna de las dos variables, esa gana, porque la shell la lee al arrancar.
- `run_command` en el chat usa siempre el valor del menú, y un cambio vale desde el siguiente comando. Su entorno se construye limpio, así que lo que exporte tu shell no le llega.
- Los comandos que el chat lanza con `run_command` no la reciben todavía.

### Feedback: fallos e ideas desde el terminal

Desde un chat no hace falta ir al menú: escribe `/feedback <texto>` en el compositor y pulsa `Enter`. Se abre este mismo formulario con la primera línea como título y el resto como descripción; si solo hay una línea, va en los dos campos, y siempre puedes editarlos. El texto no llega al modelo ni se añade a la conversación, y no se publica nada hasta que pulsas `Ctrl+S`. Para enviar al modelo un mensaje que empiece por esa palabra, escribe `//feedback`.

`Enter` sobre **Feedback** abre un formulario corto:

- **Kind**: `Bug report` o `Idea or goal` (`←`/`→`).
- **Title** y **Description** (`Tab` pasa al siguiente campo; en la descripción, `Enter` añade una línea).
- **Attach the environment** (`Espacio` lo activa o desactiva): la versión de lazarobox, el sistema (y si es WSL), la shell, la terminal (`TERM_PROGRAM`) y los motores de IA detectados con su versión. Se ve entero antes de enviarlo; nunca incluye rutas, nombres de usuario ni claves.

`Ctrl+S` envía el issue a GitHub con tu propio `gh` (`gh issue create`): el de fallos con la etiqueta `bug` o el de ideas con `idea` (las ideas llegan al tablero de Goals del proyecto). El issue sigue la forma de los formularios del repositorio: una sección `### What happened` (o `### The idea`) con la descripción y, si lo adjuntas, `### Environment`. Tras pulsar `Ctrl+S`, el pie dice `Looking for similar issues, then sending…` hasta que termina; al enviar desde la lista de issues parecidos, dice `Sending to GitHub…`. Al terminar, el formulario muestra `Sent:` y el enlace del issue, que se abre con `Ctrl+O` o con un clic. Si `gh` falla, el formulario se queda con todo lo escrito y el pie muestra su mensaje; `Ctrl+S` lo vuelve a intentar. **lazarobox solo envía algo cuando pulsas `Ctrl+S`, y siempre a través de tu sesión de `gh`: no guarda ningún token de GitHub.** GitHub solo conserva las etiquetas si tienes permiso de escritura en el repositorio.

Antes de crear nada, `Ctrl+S` busca issues abiertos parecidos, para no duplicar uno que ya existe. Busca con las palabras clave del título (`gh issue list --state open --search`) y solo muestra los que comparten al menos dos palabras con él. Si los hay, el formulario los lista (`#583 …`) en lugar de los campos. `↑`/`↓` elige uno; `Enter` añade tu descripción y el entorno como comentario a ese issue (`gh issue comment`), sin crear otro, y muestra el enlace del comentario. Si el comentario falla, también por no tener `gh` o no haber iniciado sesión, el formulario dice por qué y mantiene el issue elegido, y `Enter` lo intenta de nuevo; nunca te lleva a la página de un issue nuevo. Si ninguno es el tuyo, `Ctrl+S` crea el issue igualmente, y `Esc` vuelve a los campos. Si no hay ninguno parecido, o la búsqueda falla o tarda más de 10 segundos, el issue se crea como siempre.

Si `gh` no está instalado o no has iniciado sesión (`gh auth login`), `Ctrl+S` abre en el navegador la página del issue ya rellena y el formulario explica por qué. `Ctrl+O` abre esa misma página directamente, para revisarla y enviarla desde allí (con `xdg-open`; en WSL con `wslview` o `rundll32.exe url.dll,FileProtocolHandler`; en macOS con `open`; si no hay ninguno, copia el enlace al portapapeles con OSC 52).

Antes de enviar nada, el título y la descripción pasan por el mismo filtro de secretos que las notas de memoria; si enmascara algo, el formulario lo muestra (`Secrets were masked; review and press Ctrl+S again`) para que lo revises. Un enlace de más de 8000 caracteres no se puede abrir (`Too long for a link: shorten the description`), pero sí enviar con `Ctrl+S`.

Desde la web, los formularios de issue de GitHub piden los mismos datos.

---

## 🔔 Avisos de actualización (`[updates]`)

lazarobox puede avisarte de que hay una versión nueva en crates.io. Cuando existe, la barra de estado muestra `update 0.16.0` y el menú muestra una nota que te indica ir a **Updates**. La fila **Updates** del menú muestra la versión que estás ejecutando (`Updates  0.15.3`); si hay una nueva, el nombre lleva un `*` y el valor dice la versión (`* Updates  0.16.0 available`).

**`Enter` sobre `Updates`** solo actúa si hay una actualización disponible (si no, el pie dice `up to date` y no hace nada):

- **Instalaste con `cargo install`** (el binario en ejecución, con rutas resueltas, incluidos los enlaces simbólicos de `~/.cargo`, está bajo `$CARGO_HOME/bin`, o `~/.cargo/bin` si `CARGO_HOME` no está definido): lazarobox cierra el menú y abre una **pestaña nueva**, que pasa a ser la activa, y ejecuta directamente `cargo install lazarobox-shell --locked --version <versión> --root <raíz>`, sin shell, donde `<versión>` es exactamente la que anuncia la fila Updates (cargo instala exactamente esa versión o falla, en lugar de instalar otra distinta) y `<raíz>` es la carpeta que contiene ese `bin`; así cargo instala siempre encima del binario en ejecución, aunque `CARGO_INSTALL_ROOT` o `install.root` apunten a otro sitio. Cerrar el menú así equivale a pulsar `Esc`: lo que no hayas guardado en el menú se descarta. Es un panel normal: ves la compilación, y sus primeras líneas, escritas por lazarobox, dicen en llano que actualiza, que puede tardar unos minutos y que no cierres lazarobox, y después qué se ejecuta (`running /home/u/.cargo/bin/cargo install lazarobox-shell --locked --version 0.16.2 --root /home/u/.cargo`).
  - **Qué `cargo`:** el que está junto al binario en ejecución (`<CARGO_HOME>/bin/cargo`) y, si no existe, el primero del `PATH` de login que ya usa lazarobox (nunca el directorio actual). Se ejecuta tal como se encontró (el proxy de rustup decide según el nombre con que se lanza). Debe ser de confianza: ni él ni ninguna carpeta por encima pueden estar bajo `/tmp` ni ser escribibles por otros, y el permiso de escritura del grupo solo se acepta (es el caso normal con umask 002) si la carpeta o el archivo es tuyo, su grupo es el tuyo y ese grupo es privado, es decir, se llama como tu usuario y no tiene más miembros que tú. Un grupo compartido (`users`, `staff`) o una carpeta de root con escritura de grupo se rechazan. Se comprueban también las carpetas que contienen el enlace a `cargo` (por ejemplo `~/.cargo/bin`) y se vuelve a comprobar al pulsar `Enter`, por si algo cambió desde el arranque. Es una regla más laxa que la de los CLIs de IA, que sigue exigiendo que ni el grupo pueda escribir. Si no la cumple, no se ejecuta nada y se muestra el comando como en el caso siguiente.
  - **`umask`:** el `cargo install` corre con `umask 022` solo para ese proceso (a través de `/bin/sh -c 'umask 022 && exec "$0" "$@"'`, que pasa los argumentos tal cual, sin interpretarlos), sin tocar el `umask` de lazarobox ni el de tus shells. Así el binario nuevo no queda con permiso de escritura para el grupo con un `umask` de `002`, y la comprobación de confianza de las herramientas sigue pasando tras actualizar.
  - **Entorno:** cargo recibe el entorno normal de un panel (el de lazarobox más `TERM`/`COLORTERM`), con el `PATH` de login; no se depura como el de los CLIs de IA, porque cargo necesita tu `RUSTUP_*`, proxy, certificados, etc. Se ejecuta desde tu carpeta personal, no desde la de un proyecto.
  - **Resultado:** si termina bien, la pestaña se cierra sola, un aviso dice `Updated to X.Y.Z. Restart lazarobox to use it.` y la fila pasa a `X.Y.Z installed: restart` hasta que reinicies. Si falla, la pestaña **se queda abierta** con una última línea en llano (`The update did not finish (error N)`, `The update could not start` o `The update stopped unexpectedly`) seguida del comando para ejecutarlo a mano, para que leas el error de cargo; ciérrala cuando quieras (`Ctrl+Espacio`, `w`, `q`). **Reinicia lazarobox** para usar la versión nueva: el proceso en marcha no se reemplaza.
- **Cualquier otra instalación** (paquete de la distribución, tarball, compilación local) o sin `cargo` en el `PATH`: **no se ejecuta nada**. La nota del menú dice `lazarobox cannot update itself here. Run:` con el comando `cargo install lazarobox-shell --locked`, y el pie dice por qué (`installed another way`, `Rust is not installed`, `Rust folder is too open` o `folder name is unusual`); sin Rust, la nota dice antes `Install Rust first (rustup.rs), then run:`. `Enter` o `y` copia el comando al portapapeles (OSC 52).

No hay interruptor: `[updates] check` solo se cambia en el fichero. Mientras el modo solo local está activo la comprobación no se ejecuta al arrancar ni con `r`, y la fila termina con ` · checks off: local only` (no cuando `[updates] check` ya es `false`); el valor guardado no se reescribe. `r` en la fila nunca calla: con `check = false` el pie dice `update checks are off`; con el modo guardado activo dice `update checks are off while local only is on`. Solo la configuración guardada decide si `r` hace una comprobación, mientras que la fila y su aviso siguen al borrador: con el modo guardado activo y su fila apagada en el borrador, el pie dice `update checks stay off until you save: local only is on now`, y el cambio se aplica tras guardar.

**Configuración** (`config.toml`):

```toml
[updates]
check = true   # por defecto; false = ninguna llamada de red y ningún aviso
```

Con `check = false` lazarobox no hace ninguna petición, no lee la caché y no muestra nada. Un valor que no sea `true` o `false` se avisa una vez al arrancar, como cualquier otro problema de configuración, y se usa el valor por defecto.

**Qué se envía.** Un único `GET https://crates.io/api/v1/crates/lazarobox-shell`, hecho con el `curl` del sistema (solo HTTPS, sin redirecciones, límite de 5 s), con las cabeceras `User-Agent: lazarobox-shell/<versión> (+https://github.com/pichu2707/lazarobox-shell)` y `Accept: application/json`. Nada más: ni identificadores, ni cookies, ni telemetría. Si `curl` no está instalado, la comprobación no hace nada, en silencio. Las entradas relativas o vacías del `PATH` nunca se usan para encontrar `curl`, `cargo` ni los CLIs de IA. `curl` respeta tu entorno habitual de proxy y certificados (`HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`, `CURL_CA_BUNDLE`); solo se ignora `~/.curlrc`.

**Cada cuánto.** Al arrancar, en segundo plano, y como máximo una vez cada 24 horas mientras la versión cacheada sea más nueva que la que ejecutas. Entre medias se lee la última respuesta de `update-check.json` en el directorio de datos de lazarobox (`$XDG_DATA_HOME/lazarobox/`, o `~/.local/share/lazarobox/`), así que una actualización conocida se sigue mostrando en cada arranque sin nueva petición. La caché guarda qué versión de lazarobox la escribió (`checked_by`). Si la escribió otra versión (o una antigua, sin ese campo) y su versión más nueva es igual o menor que la que ejecutas, por ejemplo tras actualizar, se comprueba en el siguiente arranque sin esperar 24 h; si la escribió esta misma versión, rige el límite de una vez al día. Límite conocido: si dos versiones de lazarobox comparten el mismo directorio de datos y se usan a la vez, cada arranque de la que no escribió la caché puede hacer una petición (como mucho una por arranque; nunca más de una al día para la misma versión). Una comprobación fallida (sin red, tiempo agotado, error de estado, respuesta ilegible) es silenciosa, conserva la versión nueva ya conocida y se reintenta pasada una hora. Si no se puede escribir la caché (directorio de solo lectura), no se comprueba nada, para no consultar la API en cada arranque. Las versiones preliminares nunca se anuncian.

**Comprobar ahora.** Sobre la fila **Updates**, `r` pregunta a crates.io en ese momento, sin mirar la caché ni el límite de 24 horas. Mientras dura, la fila dice `checking…`; después muestra el resultado como cualquier otra comprobación (y lo guarda en la caché). Una comprobación fallida vuelve en silencio a lo que ya se sabía. Con `check = false`, o tras instalar una versión en esta sesión, `r` no hace nada y el pie no lo ofrece.

---

## ⭐ Pedir una estrella (`[notices]`)

Cuando ya has usado el chat en al menos cinco días distintos (días con una respuesta completa en `chat.db`), lazarobox puede pedirte una estrella en GitHub, una vez por ejecución, en la línea de ayuda del chat enfocado: `Enjoying lazarobox? g: star it on GitHub with gh · any other key: not now`. Solo aparece con el chat en reposo, el compositor vacío y ninguna aprobación pendiente en ningún panel; nunca durante un turno.

- **`g`** con `gh` instalado y con sesión iniciada: `gh api -X PUT user/starred/pichu2707/lazarobox-shell` con tu propio `gh`, y una línea en el chat con el resultado. Si falla, se abre la página del repositorio. Sin `gh` (o sin sesión), `g` abre `https://github.com/pichu2707/lazarobox-shell` en el navegador (o la nombra, si no hay con qué abrirla). En cualquier caso no se vuelve a preguntar.
- **Cualquier otra tecla** la descarta y llega al compositor como siempre. Se vuelve a preguntar solo con una versión de lazarobox más nueva que la del descarte y pasados al menos 60 días.

**Qué se consulta.** Solo cuando se cumplen las condiciones anteriores y tienes `gh` con sesión, al arrancar, `gh api user/starred/pichu2707/lazarobox-shell` (una lectura: si ya diste la estrella, no se pregunta nunca). Sin `gh` no se consulta nada. La estrella nunca se envía sola: solo con tu `g`. Mientras el modo solo local está activo nada de esto se ejecuta: ni la lectura al arrancar ni el aviso. La respuesta se guarda en `star.json` en el directorio de datos de lazarobox (`$XDG_DATA_HOME/lazarobox/`, o `~/.local/share/lazarobox/`), modo 0600; no se envía a ningún otro sitio.

**Configuración** (`config.toml`):

```toml
[notices]
star = true   # por defecto; false = ni consulta ni aviso
```

---

## 🤖 Menú de IA

Con `Ctrl+Espacio` y `m` se abre el menú; la pestaña **Models** (`2`, o `Tab` desde Settings) muestra el motor general (**Set all tasks**) y una fila por tarea. `Enter` sobre una fila de tarea abre su selector de dos niveles (motor y modelo); `Esc` vuelve un nivel. La fila `custom…` permite escribir o pegar el nombre de un modelo. `r` sobre una fila de tarea o dentro del selector vuelve a detectar los motores.

![Menú de IA: pestaña Models y selector de motor y modelo](docs/assets/ai-menu.gif)

Tras las filas de tarea (las dos últimas, `orchestrate` y `simple`, son las del coordinador y las del worker `simple` del [orquestador](#orquestador-de-agentes-experimental)), la pestaña **Models** sigue con la sección **ODD + RDD roles**: `Set all ODD + RDD roles`, `judge-a` y `judge-b` (los [jueces de aceptación](#orquestador-de-agentes-experimental); `Set all tasks` no los toca), y después la fila **Hugging Face** (ver «Descargar modelos de Hugging Face») y la fila **Local only**, la última de la pestaña. **Local only** muestra `off` u `on` y alterna con `h`/`l`, las flechas, `Espacio` o `Enter`; `s` escribe solo `ai.local_only` (como `true` o `false`) y `Esc` lo descarta. Mientras está activo en el menú, las filas de tarea cuyo motor es de la nube terminan con ` · off: local only` y el selector de motor no lista ningún motor en la nube, y termina con la nota `cloud engines hidden: local only is on`; la marca y el selector siguen a la fila antes de guardar, y la fila nunca cambia una asignación. Guardarlo activado detiene el trabajo en la nube que ya corre: un turno de chat o una compactación en un motor rechazado se cancela con la línea de transcripción `local only is on: the <engine> turn was stopped`, y los workers en ejecución o en cola de una ejecución en un motor rechazado se cancelan con `worker N: stopped: local only is on`; el trabajo en motores locales sigue. Una ejecución cuyo coordinador está en un motor rechazado se cancela entera, como la cancela Ctrl+C, con sus workers locales, con la línea `run cancelled: its coordinator <engine> is off while local only is on`; un mensaje aparcado en el compositor se conserva. En una ejecución con coordinador local solo se detienen los workers en motores rechazados, y una ejecución cuyo último worker se detuvo así termina con `run ended: local only stopped its last worker`. Los workers que esperan tu respuesta (pendientes de entrada o fallidos) no se cancelan: solo se bloquean, y un reintento suyo se rechaza con el motivo. Un worker, un reintento o un juez que empiece tras guardar en un motor de la nube se rechaza. Desactivarlo no reinicia nada, y las conversaciones guardadas y los registros de ejecución se quedan como están. Una edición a mano de `config.toml` se aplica en el siguiente arranque. Una fila de juez sin asignar muestra `(default)`; su selector tiene `(default)` como primera entrada y un servidor local en ella no lleva la marca `not recommended`. La pestaña **Tools** (`3`) tiene las filas **Tools**, **Search**, **Write**, **Exec**, **Git**, **Git write**, **Issue draft**, **Approval** y **Orchestrator**, y la pestaña **Chat** (`5`) tiene **Profile**, **Context**, **Memory** (engram) y **Local memory** (la memoria del proyecto en `.lzr/`, activa por defecto). **Approval** alterna con `h`/`l` (o las flechas) entre `ask` y `run`, el modo de aprobación de los comandos que pide un modelo (`ai.tools.approval`); `s` lo guarda en `[ai.tools]` de `config.toml`, `Esc` lo descarta. El cambio no actúa sobre un chat abierto ni sobre una aprobación pendiente: solo llega a los paneles de chat que abras después y al siguiente cambio de conversación.

`s` guarda la elección en la tabla `[ai]` de `config.toml` (y la de cada tarea en `[ai.tasks.*]`); `Esc` en el nivel superior la descarta. `Enter` nunca guarda ni cierra el menú. Mientras la elección difiera de la guardada, el pie del menú muestra `unsaved changes · s to save · Esc discards`.

El catálogo de modelos de Ollama es solo informativo y puede estar desactualizado. Los modelos del catálogo que no están instalados aparecen como `download required` y no se pueden elegir. Para usar uno, descárgalo desde la fila `download from Ollama…` (ver «Descargar modelos de Ollama») o instálalo tú (`ollama pull <modelo>`), y pulsa `r`. lazarobox solo descarga tres cosas, y solo cuando tú lo confirmas: modelos GGUF de Hugging Face (ver «Descargar modelos de Hugging Face»), modelos de Ollama a través de tu propio servidor de Ollama (ver «Descargar modelos de Ollama») y, como única excepción a «lazarobox no instala nada», `llama-server` (ver «Instalar llama-server (la excepción)»). Ninguna conversación de chat pide nunca a un servidor que descargue un modelo.

Se detectan estos motores: `ollama`, `lmstudio`, `llamacpp` y `vllm` (servidores locales) y los CLIs `claude`, `codex`, `gemini` y `opencode`. Los servidores se consultan en su puerto habitual (o en el que fijes en `[ai.servers]`, ver abajo) y los CLIs se buscan en el `PATH`. El menú marca como `detected · not in chat yet` los motores detectados que aún no tienen adaptador de chat (hoy solo `opencode`), y no deja elegirlos.

**Marcas de herramientas.** En la lista de modelos de Ollama, un modelo instalado que declara soporte de herramientas lleva `🔧` junto a `✓` (`llama3:8b ✓ 🔧`) cuando tiene 3B parámetros o más, y `tools: unreliable` si es más pequeño, porque los modelos pequeños suelen fallar al llamar herramientas. Un modelo sin soporte, con soporte desconocido o de tamaño desconocido no lleva marca. La marca es informativa: no impide elegir el modelo, y se muestra también con `[ai.tools] enabled = false`. En `TERM=linux` (la consola de Linux) o con un locale que no es UTF-8, `🔧` se escribe `tools`. Para saber si un modelo declara herramientas, la detección envía una petición `POST /api/show` por modelo a tu servidor de Ollama en `127.0.0.1` (como máximo 32 por detección, 4 a la vez y 2 segundos en total; el resultado se recuerda por digest mientras lazarobox está abierto). No se envía nada a ningún otro sitio, y la detección sigue sin tocar `/api/pull`, `/api/delete` ni `/api/push`.

Si tu terminal no tiene una fuente de emoji, `🔧` se dibuja como una caja vacía (síntoma típico en zutty con `TERM=xterm-256color`): lazarobox no puede detectarlo, así que fuerza la marca de texto con `[ai] tool_mark = "text"`. Valores: `"auto"` (por defecto: la regla de arriba), `"emoji"` (siempre `🔧`, también en la consola de Linux o con un locale que no es UTF-8) y `"text"` (siempre `tools`, en todas las listas donde aparece la marca). Cualquier otro valor vuelve a `"auto"` y lo avisa al arrancar (`ai.tool_mark: expected "auto", "emoji" or "text"`). Se lee al arrancar: reinicia lazarobox tras cambiarlo.

En la lista de motores, `claude`, `codex` y `gemini` detectados llevan `🔧` (o `tools` en `TERM=linux` o con un locale que no es UTF-8) tras su estado: sus herramientas están verificadas. No lo llevan `opencode`, `ollama`, un motor no detectado, uno rechazado (`refused`) ni `claude` cuando pide actualizarse (`update needed`), y tampoco las filas de modelos de un CLI. Se muestra también con `[ai.tools] enabled = false`.

En las pantallas de descarga de Ollama, una fila de `Popular` lleva `🔧` si la tarjeta de la biblioteca declara `tools` y el mayor tamaño que cabe en tu PC tiene 3B o más (`tools: unreliable` si es menor); cada fila de `Sizes` usa el tamaño de su propia etiqueta. No hay peticiones nuevas: la marca sale de la tarjeta ya leída. La pantalla de confirmación no lleva marca.

La detección es de solo lectura y solo usa `127.0.0.1`: no se envían credenciales ni datos de tus paneles, y no se ejecuta nada salvo `--version` de los CLIs encontrados.

Si un servidor escucha en otro puerto (por ejemplo, porque el suyo está ocupado), indícalo en `config.toml`. La detección y el chat usan ese mismo puerto, siempre en `127.0.0.1`:

```toml
[ai.servers.llamacpp]
port = 39080
```

Valen `ollama`, `lmstudio`, `llamacpp` y `vllm`; un puerto fuera de 1–65535 o que no sea un número se ignora con un aviso al arrancar y se usa el habitual. El menú solo escribe `managed` y `model` de llamacpp (abajo) y conserva el resto de la tabla al guardar. Un `port` cambiado a mano se aplica al reiniciar lazarobox.

**Ventana de contexto de Ollama.** lazarobox lee la ventana máxima de cada modelo en la misma respuesta `POST /api/show` que ya usa la detección (sin peticiones nuevas) y pide a Ollama `num_ctx` igual al menor valor entre esa ventana y un tope, para que los modelos con ventanas enormes no reserven tanta memoria de vídeo. Cada turno de un mismo modelo lleva los mismos valores, así que Ollama no recarga el modelo entre mensajes. El historial que se envía descuenta el prompt del sistema y las herramientas de la ventana: se omiten primero los mensajes más antiguos, siempre por pares (pregunta y respuesta), y la conversación muestra `earlier messages are not sent to the model`. Si el mensaje más reciente y la configuración ya superan la ventana, se envía igualmente y la conversación lo avisa. Si no se puede leer la ventana de un modelo, no se envía `num_ctx`, el historial se limita a 12.000 caracteres menos lo que ocupan el prompt del sistema y las herramientas (nunca menos de 4.000) y la barra de estado avisa una vez por modelo (`window unknown for <modelo>: 12k chars`).

```toml
[ai.servers.ollama]
num_ctx_cap = 16384        # opcional: tope de tokens de contexto que se piden (por defecto 16384)
```

`num_ctx_cap` es un número entero de 1024 a 1048576. Un tope mayor usa más memoria de vídeo (la caché de contexto crece con él) y deja más historial; uno menor ahorra memoria y recorta antes. Un valor incorrecto se cambia por el predeterminado con un aviso al arrancar (`ai.servers.ollama.num_ctx_cap: expected a whole number of tokens from 1024 to 1048576`). El menú no escribe esta clave y la conserva al guardar. El tiempo que el modelo sigue cargado se ajusta con `keep_alive` (abajo). Cuando lazarobox conoce la ventana del modelo, manda el tope y un `PARAMETER num_ctx` del Modelfile no se respeta. Cuando no la conoce, no envía `num_ctx` y se aplica el valor del Modelfile (o el predeterminado de Ollama). El aviso del mensaje demasiado grande (`this message and the setup are about … tokens`) sale una vez por racha, y de nuevo solo tras un envío que cabe. Un worker del orquestador en Ollama manda su prompt en un solo mensaje: si el prompt y el setup no caben en esa ventana, su transcripción empieza con `the worker prompt and setup are about … tokens, over the …-token window: the server may cut them`, porque Ollama lo recorta sin avisar.

Un servidor instalado (su binario está en el `PATH`) que no responde aparece en el selector como `not running`. Al elegirlo, el menú dice en qué puerto lo busca y cómo arrancarlo, por ejemplo `llamacpp not running on 127.0.0.1:39080 · start it, then press r: llama-server --port 39080 -m <model.gguf>`. Enter o `y` copia esa línea; arranca el servidor, pulsa `r` y aparecen sus modelos. lazarobox no arranca el servidor por ti, salvo el de llama.cpp si se lo pides (abajo).

**Caché del prompt de Ollama y llama.cpp.** Dos claves opcionales ajustan cómo reutiliza cada servidor el trabajo de un mensaje para el siguiente. Sin `cache_prompt`, lazarobox no envía nada a llama.cpp y usa su valor habitual; sin `keep_alive`, a Ollama le envía `30m`:

```toml
[ai.servers.ollama]
keep_alive = "30m"      # cuánto tiempo sigue cargado el modelo tras un mensaje

[ai.servers.llamacpp]
cache_prompt = true     # reutiliza la parte del prompt que no cambia
```

- `keep_alive` admite una duración como las de Ollama (`"30m"`, `"1h30m"`, `"45s"`), un número entero de segundos, o `-1` para no descargarlo nunca y `0` para descargarlo al terminar. Sin la clave, lazarobox envía `30m` a Ollama (Ollama, por su cuenta, lo descarga a los 5 minutos); un valor puesto se envía tal cual.
- `cache_prompt` es `true` o `false`; se envía tanto al llama-server gestionado como a uno que arranques tú.
- Cada clave va solo a su servidor, en el chat, los resúmenes, la compactación y los agentes del orquestador. Un valor incorrecto se ignora con un aviso al arrancar. Se leen al arrancar lazarobox: un cambio en el archivo se aplica al reiniciar.

**El nombre del modelo debe coincidir con `--alias`.** Un `llama-server` anuncia su modelo en `/v1/models` con el id que le pongas con `--alias`; sin `--alias` usa la ruta o el nombre del archivo GGUF. lazarobox compara ese id con el modelo configurado: si no coinciden, el chat dice `llamacpp: the server at 127.0.0.1:<puerto> does not serve "<modelo>": start llama-server with --alias <modelo>, …` y después los ids que sirve (como mucho tres) (la fila de la tarea y el selector marcan `not served`). No hay nada que descargar: arranca `llama-server` con `--alias <modelo>` (por ejemplo `llama-server -m qwen.gguf --alias qwen`) o configura el modelo con el nombre que sirve.

**llama.cpp gestionado por lazarobox.** Si no quieres tener una pestaña abierta con `llama-server`, lazarobox puede arrancarlo y pararlo por ti:

```toml
[ai.servers.llamacpp]
managed = true
model = "/ruta/al/modelo.gguf"
args = ["-ngl", "99", "-c", "16384"]   # opcional
idle_minutes = 15                       # opcional: 0 = no pararlo nunca
```

**Desde el menú, sin editar nada.** Con `llama-server` instalado pero sin responder (o, si ya está gestionado, aunque responda otro `llama-server` en el puerto), el selector de modelos de llamacpp lista, marcados `lazarobox starts it`, los `.gguf` que encuentra en:

- `~/.local/share/llama.cpp/models` (o `$XDG_DATA_HOME/llama.cpp/models`);
- la caché de llama.cpp: `$LLAMA_CACHE`, o `~/.cache/llama.cpp` (en macOS también `~/Library/Caches/llama.cpp`);
- la caché de Hugging Face: `$HF_HUB_CACHE`, `$HF_HOME/hub` o `~/.cache/huggingface/hub`.

Al elegir uno y guardar, el menú escribe `managed = true` y ese `model` y lazarobox arranca `llama-server` en ese momento, sin reiniciar: la barra de estado dice `starting llama-server with <archivo>…` y luego `llama-server is ready` o por qué no arrancó. De un modelo dividido (`-00001-of-00003.gguf`) solo aparece la primera parte, que carga las demás; los proyectores de visión (`mmproj`) no aparecen. Sin ningún `.gguf` sigue la nota para arrancarlo a mano. `llama-server` carga un solo modelo: elegir otro para cualquier tarea pasa a él las tareas que usaban el anterior, y al guardar se para el servidor anterior y arranca el nuevo. Si cambias de idea y ninguna tarea se queda con el modelo, no se guarda ni se arranca nada.

- En el selector de modelos, el `model` configurado aparece como `lazarobox starts it` aunque el servidor no esté en marcha, y se puede elegir.
- Arrancar lazarobox no lanza nada. El primer mensaje del chat con llamacpp (o guardar el menú tras elegir un modelo, arriba) arranca `llama-server --host 127.0.0.1 --port 39281 -m <modelo>` y espera a que responda (hasta 90 s mientras carga el modelo); los siguientes mensajes reutilizan el mismo servidor.
- Usa el puerto 39281, poco habitual a propósito; `port` lo cambia. Cada modelo tiene su propio servidor: si en ese puerto ya hay otro, lazarobox prueba los siete siguientes (39282-39288).
- `args` añade argumentos a `llama-server` detrás de los que pone lazarobox, por ejemplo `-ngl 99` (capas en la GPU), `-c 16384` (contexto) o `--jinja`. Cada elemento de la lista es un argumento tal cual, sin pasar por ninguna shell (`"--alias", "mi modelo"` son dos). Solo se configura en el archivo; el menú no lo toca. Si la lista incluye algo que fija lazarobox (`--host`, `--port`, `-m` o `--model`, también como `--port=8080`) o no es una lista de textos, se ignora entera con un aviso al arrancar.
- Se para solo tras `idle_minutes` minutos sin usarlo (15 por defecto), para liberar la memoria de la GPU; el siguiente mensaje lo arranca otra vez y espera a que cargue el modelo. Un mensaje que aún se está respondiendo nunca se corta: el tiempo cuenta desde que termina. `0` no lo para nunca. En el menú, la fila `llama-server idle` de Settings pasa por `5 min`, `15 min`, `30 min` y `never` (`h`/`l`) y se guarda con `s`; el cambio vale al momento, sin reiniciar. Un valor del archivo fuera de esos pasos (por ejemplo `45`) se muestra tal cual. Un valor incorrecto se cambia por 15 con un aviso al arrancar.
- Se para al salir de lazarobox, también si cierras la pestaña de la terminal. Si lazarobox se cae o se fuerza su cierre, lo para el vigilante (ver «Al cerrar lazarobox»), también en macOS; en Linux, además, el núcleo lo mata con lazarobox.
- Si en esos puertos ya hay un `llama-server` listo con el mismo archivo de modelo (otro lazarobox abierto, o uno que arrancaste tú en una terminal), lazarobox lo usa tal cual y no arranca nada. Ese servidor no es suyo: no lo para al salir, por inactividad ni al cambiar de modelo; si desaparece, el siguiente mensaje arranca el propio. Solo usa uno cuyo socket sea de tu usuario, para que otro usuario de la máquina no pueda hacerse pasar por él y leer tus mensajes (en Linux lo mira en `/proc/net/tcp`; en macOS, con `lsof`).
- Si en un puerto responde otra cosa (otro modelo, un servidor que aún carga, otro programa), lazarobox no lo toca y arranca el suyo en el primer puerto libre: usar otro modelo, más o menos potente, nunca queda bloqueado por el que ya corre. Si los ocho puertos están ocupados, no arranca nada y el chat dice `llama-server not started: no free port on 127.0.0.1 from 39281 to 39288`.
- Quien arranca un servidor es quien lo para. Mientras responde a otro lazarobox, la parada por inactividad espera y vuelve a contar desde entonces. Al salir, la pregunta lo nombra, `Quit? still running: llama-server (shared) (y/n)`, porque salir corta esa respuesta; el siguiente mensaje del otro arranca un servidor propio. Si en ese momento no responde a nadie, salir no corta nada y no se nombra.
- Las pestañas y los paneles de un mismo lazarobox comparten su servidor: esto solo pasa entre lazarobox distintos, en otra ventana o en otra pestaña de tu terminal con su propio lazarobox.
- Su salida queda en `~/.local/state/lazarobox/llama-server.log` (o `$XDG_STATE_HOME/lazarobox`), que se vacía en cada arranque. Si no arranca, el chat muestra su última línea.
- `model` debe ser una ruta absoluta: `~` no se expande y una ruta relativa se leería desde la carpeta en que arrancaste lazarobox.
- Antes de cada arranque se comprueba que el archivo de `model` existe. Si falta, no se arranca nada y el chat dice `llama-server not started: model file not found: <ruta>`. No se comprueba al cargar la configuración: si el modelo está en un disco que montas más tarde, el siguiente mensaje ya funciona.
- `llama-server` se busca en el `PATH` de login que ya usa lazarobox (nunca en el directorio actual), así que funciona también si abres lazarobox desde el lanzador del escritorio. El nombre del modelo en la tarea del chat da igual (llama-server lo ignora); sin modelo asignado se envía la ruta.
- Un valor incorrecto de `managed` o `model` se ignora con un aviso al arrancar, y el servidor no se gestiona.

Límites de esta fase:

- No se admiten endpoints personalizados: el host es siempre `127.0.0.1`.
- Los alias de shell no se detectan: el binario debe estar en el `PATH`.
- Al arrancar desde un lanzador de escritorio o rofi, el `PATH` suele ser mínimo. lazarobox pregunta una vez a tu shell de login (`$SHELL -l -i -c`; `/bin/sh` si `$SHELL` no está definido) y pone sus carpetas al principio del `PATH`, seguidas de las del proceso que falten, tanto para detectar los CLIs como para lanzarlos en el chat: así se elige el mismo ejecutable que en tu terminal, y una copia antigua en `/usr/local/bin` no tapa la tuya. La shell arranca con el `PATH` del proceso más `/usr/local/bin:/usr/bin:/bin`, para que tus archivos rc (`brew shellenv`, nvm) encuentren `tr`, `readlink` y demás. Si `$SHELL` falla, se prueba una vez `/bin/bash -l -c` (salvo que `$SHELL` ya sea bash; lee los archivos de login pero no `~/.bashrc`); entre las dos consultas comparten un límite total de unos 3 s. Si ambas fallan o tardan demasiado, se usa el `PATH` del proceso tal cual. El entorno del proceso no se modifica. La consulta ejecuta tus archivos rc interactivos al arrancar, así que cualquier demonio que lancen (por ejemplo `ssh-agent`, o un autoarranque de tmux o zellij) también se inicia en ese momento.

### Instalar llama-server (la excepción)

lazarobox no instala programas: detecta los que ya tienes. **`llama-server` es la única excepción**, y solo si tú la pides: con llamacpp en `not installed`, su lista de modelos ofrece `install llama-server…`. Nada se descarga hasta que confirmas cada paso con `y`.

| Tema | Qué hace |
|------|----------|
| Qué se descarga | El archivo `llama-<tag>-bin-…tar.gz` de la última versión de [ggml-org/llama.cpp](https://github.com/ggml-org/llama.cpp/releases) que tiene un build para tu sistema. Eliges la variante: CPU, Vulkan (solo en Linux y solo si hay un driver Vulkan instalado) o Metal (macOS). |
| De dónde | Solo de `github.com/ggml-org/llama.cpp`, con el `curl` del sistema (HTTPS). La URL la construye lazarobox; no se sigue ninguna otra. No se lee ningún token de GitHub. |
| Cómo se verifica | El sha256 del archivo se compara con el `digest` que publica GitHub; si no coincide, se borra y no se extrae nada. Si `gh` está instalado y con sesión iniciada, se ejecuta además `gh attestation verify` y un fallo detiene la instalación; sin `gh` (o sin sesión) el asistente avisa de que la atestación no se verificó y sigue. Antes de activarlo se ejecuta `llama-server --version`; si falla, no se activa. |
| Dónde queda | `$XDG_DATA_HOME/lazarobox/llama.cpp/` (por defecto `~/.local/share/lazarobox/llama.cpp/`): una carpeta por versión y `current` apuntando a la activa. Se conserva la versión anterior para volver atrás a mano. |
| Orden en el `PATH` | La carpeta `current` se añade **al final** del `PATH`: un `llama-server` tuyo (el del sistema) siempre gana. Si ya hay uno, `install llama-server…` no se ofrece. |
| Avisos de versión | Con una instalación propia, al abrir llamacpp se pregunta una vez por ejecución si hay una versión más nueva (de la misma variante que instalaste, también Vulkan) y, si la hay, el pie lo dice, salvo que ya muestre otro aviso. Nunca se instala sola. No se pregunta con `[updates] check = false`, y sin red no dice nada. |
| Cómo quitarlo | Con una instalación propia, la lista de llamacpp ofrece `remove the llama.cpp install`: pregunta `y`/`n` y borra `$XDG_DATA_HOME/lazarobox/llama.cpp/` entero. Si el `llama-server` gestionado está en marcha, se para antes de borrar. Nunca toca un `llama-server` del sistema. También puedes borrar esa carpeta a mano. |

Si prefieres hacerlo tú, la fila `I'll do it myself (copy instructions)` copia al portapapeles cómo hacerlo a mano y no descarga nada. Al terminar, el asistente ofrece descargar un modelo de Hugging Face.

### Descargar modelos de Hugging Face

La lista de modelos de llamacpp termina en la fila `download from Hugging Face…`; sin `llama-server` instalado sigue disponible (la descarga solo necesita `curl`) y avisa de que hace falta `llama-server` para ejecutar el modelo. Desde ahí:

1. **Elige un modelo de la lista.** Al entrar se muestran los modelos de texto GGUF más descargados **que caben en la memoria de tu PC**, con su tamaño estimado (`Qwen/Qwen3-4B-GGUF  630088 ↓  ~2.5 GB`): se eligen con `j`/`k` y `Enter`, sin escribir nada. El tamaño se estima con los parámetros del modelo a unos 5 bits por parámetro (como `Q4_K_M`), y un modelo cabe si ocupa como mucho el 70% de la RAM.
   **O busca.** `Esc` en esa lista abre el campo de búsqueda: escribe un texto para buscar repos GGUF (los más descargados primero) o pega su id, `owner/repo` (por ejemplo `Qwen/Qwen2.5-0.5B-Instruct-GGUF`). Al buscar se muestra todo, y lo que no cabe en tu PC lleva la marca `too big for this PC`.
2. **Elige el archivo.** Se listan solo los `.gguf` con su cuantización y su tamaño (`Q4_K_M  1.1 GB  …`). Un modelo dividido en partes cuenta como uno, con el tamaño de todas. La primera fila dice la licencia.
3. **Confirma.** Antes de bajar nada se muestra qué archivo es, su tamaño, el repo, la **licencia y un enlace para leerla**, la carpeta de destino y el espacio libre. Nada se descarga hasta que pulsas `y`; `n` o `Esc` vuelve atrás. Si no hay espacio, lo dice y `y` no hace nada.
4. **Descarga.** Va en segundo plano, una a la vez. La fila muestra `↓ 42% <archivo> · <licencia>` y la barra de estado `↓ 42%`. `Enter` sobre la fila ofrece cancelarla; lo ya bajado se conserva y, si vuelves a elegir el mismo archivo, sigue donde se quedó. Al terminar se comprueban el tamaño y el sha256 que publica el Hub; un archivo que no coincide se borra.
5. **Úsalo.** Al terminar, el modelo aparece en la misma lista y, al elegirlo, lo arranca el `llama-server` gestionado (ver «llama.cpp gestionado»).

**Dónde se guarda.** En la caché estándar de Hugging Face, la misma que lee la lista de modelos y que usan `hf`, `huggingface_hub` y llama.cpp: `$HF_HUB_CACHE`, o `$HF_HOME/hub`, o `~/.cache/huggingface/hub`, con su estructura habitual (`models--<owner>--<repo>/blobs`, `snapshots`, `refs`). Para borrar un modelo, usa `d` sobre su fila (ver «Borrar un modelo»), o `hf cache delete`.

**Cuenta de Hugging Face.** Los repos públicos no necesitan cuenta. Para los de acceso restringido o privados, conecta tu cuenta en la fila `Hugging Face` de la pestaña Models, justo antes de `Local only`:

- `Enter` abre un campo donde pegas un token de acceso (se ve como `••••`). Debajo aparece el enlace para crear uno de lectura, `https://huggingface.co/settings/tokens/new?tokenType=read`, en una línea propia para que el terminal lo deje pulsable; `Ctrl+O` lo abre en el navegador, y con `Mouse` activado también basta con hacer clic en esa línea. lazarobox lo comprueba con el Hub y muestra tu usuario. Si el Hub lo rechaza, dice `Hugging Face did not accept the token` y no guarda nada. `Esc` mientras se comprueba la cancela y tampoco guarda el token.
- El token se guarda en el mismo archivo que `hf auth login`: `$HF_TOKEN_PATH`, o `$HF_HOME/token`, o `~/.cache/huggingface/token`, con permisos `0600`. Nunca va a `config.toml`, ni se muestra, ni aparece en la línea de comandos de ningún proceso.
- Con una cuenta conectada, `Enter` ofrece desconectarla (`y/n`), que borra ese archivo. `d` hace lo mismo con cualquier token guardado, aunque no se haya podido comprobar (sin red, o un token que el Hub ya no acepta).
- Si la variable `HF_TOKEN` está definida, manda sobre el archivo, y la fila lo indica: `token set (HF_TOKEN)`.

**Qué se envía.** Solo cuando estás en este flujo (nunca al arrancar ni en segundo plano), con el `curl` del sistema, solo por HTTPS a `huggingface.co` (las descargas siguen sus redirecciones a su CDN, también solo HTTPS):

- la búsqueda (`/api/models?search=…&filter=gguf`) y, al entrar, la lista de los más descargados (`/api/models?filter=gguf&pipeline_tag=text-generation`);
- los datos del repo y su lista de archivos;
- los archivos que confirmas;
- con una cuenta, la comprobación `/api/whoami-v2`.

El token va en la cabecera `Authorization` y solo a `huggingface.co`; `curl` no lo reenvía al CDN. Como en la comprobación de versiones, `curl` respeta tu proxy y tus certificados y se ignora `~/.curlrc`. Sin `curl` en el `PATH`, el flujo dice `Hugging Face needs curl on the PATH`.

### Descargar modelos de Ollama

Con el servidor de Ollama en marcha (detectado como `available`), la lista de modelos de ollama termina en la fila `download from Ollama…`. Sin servidor la fila no aparece, porque quien descarga es él. Desde ahí:

1. **Elige un modelo.** Se muestran hasta 20 de los modelos más populares de la biblioteca de Ollama **que caben en la memoria de tu PC**, con sus descargas y los tamaños que caben (`llama3.2  86.3M pulls  1b 3b`), sin escribir nada. Quedan fuera los modelos de embeddings y los que solo funcionan en la nube. El tamaño se estima como en Hugging Face: 5 bits por parámetro, y cabe si ocupa como mucho el 70% de la RAM. Los tamaños «efectivos» (`e2b`, `e4b`) no dicen cuánto ocupa la descarga, así que no cuentan para esa estimación.
2. **Elige el tamaño.** Cada etiqueta aparece como `<modelo>:<etiqueta>` con su tamaño exacto, la suma de las capas de su manifiesto (`llama3.2:3b  2.0 GB`). Lo que no cabe lleva la marca `too big for this PC` y se puede elegir igualmente. Si un manifiesto no se pudo leer, la fila dice `size unknown`.
3. **Confirma.** Antes de bajar nada se muestran el modelo y su tamaño, la **licencia** (la primera línea de cada capa de licencia, o `license: not stated`) con el enlace para leerla (`https://ollama.com/library/<modelo>:<etiqueta>`), la carpeta donde Ollama guarda los modelos y el espacio libre. Nada se descarga hasta que pulsas `y`; `n` o `Esc` vuelve atrás.
4. **Descarga.** La hace tu servidor de Ollama, en segundo plano. Solo corre una descarga a la vez, sea de Hugging Face o de Ollama: mientras una corre, `Enter` en la fila de la otra dice `a download is already running`. La fila muestra `↓ 42% <modelo>:<etiqueta> · <licencia>` y la barra de estado `↓ 42%`. `Enter` sobre la fila ofrece cancelarla; Ollama conserva lo ya bajado y, si vuelves a elegir la misma etiqueta, sigue donde se quedó.
5. **Úsalo.** Al terminar se vuelven a detectar los motores y el modelo aparece en la lista de ollama.

**Dónde se guarda.** Donde lo guarda tu servidor de Ollama; lazarobox nunca escribe en su almacén. Normalmente es `$OLLAMA_MODELS`, `~/.ollama/models` o, con el servicio de Linux, `/usr/share/ollama/.ollama/models`. La confirmación muestra la primera de esas carpetas que encuentra, y si no encuentra ninguna dice `the Ollama server's models folder`. Para borrar un modelo, pulsa `d` sobre su fila (ver «Borrar un modelo») o usa `ollama rm <modelo>`.

**Borrar un modelo.** En la lista de modelos de ollama, con el cursor sobre un modelo descargado (`✓`), el pie muestra `d delete`. `d` abre una confirmación con el nombre, el tamaño y el aviso de que no se puede deshacer. Solo una `y` sin modificadores la confirma; cualquier otra tecla vuelve atrás y una tecla mantenida no cuenta. El borrado lo hace tu servidor de Ollama (`DELETE /api/delete` en `127.0.0.1`, con el nombre en el cuerpo JSON). Al terminar, un aviso dice el resultado y se vuelven a detectar los motores. Como Ollama comparte capas entre modelos, el tamaño es un máximo: el aviso dice `freed up to …` y puede liberarse menos.

En la lista de modelos de llama.cpp, `d` funciona igual sobre un archivo `.gguf` que encontró la búsqueda de modelos. La confirmación nombra el archivo, su carpeta y su tamaño (`size: measuring…` hasta que lazarobox lo mide; `y` espera a tenerlo). Un modelo dividido (`-00001-of-00003.gguf`) se borra entero, con todas sus partes, y el tamaño es su suma. Si el archivo está en la caché de Hugging Face, compartida con `hf`, `huggingface_hub` y llama.cpp, la confirmación avisa de que esas herramientas tendrán que volver a descargarlo; se borran juntos el enlace del snapshot y su blob, un blob que otro snapshot sigue usando se queda, y una carpeta de snapshot o de repositorio que queda vacía se borra (con su `refs/` y los marcadores vacíos de `.no_exist`, solo si no queda nada más). Antes de borrar, lazarobox vuelve a comprobarlo todo: el archivo, con los enlaces seguidos, tiene que estar dentro de las carpetas de modelos; tiene que ser un `.gguf` normal, o un enlace a un blob de su mismo repositorio; y solo se borran archivos y carpetas ya vacías, nunca una carpeta entera. Los archivos `.incomplete` de una descarga a medias y los `mmproj` no se tocan. Un modelo que usa una tarea, el modelo del llama-server gestionado o uno que el llama-server tiene cargado se rechazan, y el aviso dice quién lo usa. Las filas de un llama-server que lazarobox no gestiona no tienen `d`: solo dan un nombre, no un archivo. Si algo falla a medias, el aviso dice qué se borró y qué no.

No se puede borrar un modelo en uso, y el aviso dice quién lo usa: una tarea que lo tiene asignado, en el borrador o en la configuración guardada (asígnale otro primero), o un turno de chat en marcha con ese modelo. Mientras corre una descarga tampoco (`a download is already running`). Se comprueba al pulsar `d` y otra vez al pulsar `y`.

**Qué se envía.** Solo cuando estás en este flujo, nunca al arrancar ni en segundo plano, y sin credenciales:

- con el `curl` del sistema y solo por HTTPS: la página `https://ollama.com/library?sort=popular` al entrar, un manifiesto de `registry.ollama.ai` por etiqueta en la pantalla de tamaños y una petición por capa de licencia en la confirmación;
- tras `y`, una sola petición `POST /api/pull` a tu servidor de Ollama en `127.0.0.1` (en su puerto, el de `[ai.servers]` si lo cambiaste), con `{"model":"<modelo>:<etiqueta>","stream":true}`.

**La página puede cambiar.** La lista sale de la página web de la biblioteca de Ollama, que no es una API publicada y puede cambiar en cualquier momento. Si no se puede leer o no trae ningún modelo, la lista muestra el catálogo incluido en lazarobox, con el aviso `could not read the Ollama library; showing the built-in list` delante.

---

## 💬 Chat de IA (experimental)

Con `Ctrl+Espacio` y `c` se abre un panel de chat con un modelo, sin salir del workspace. Es una función **experimental**. Funciona con **Ollama** (local: debe estar instalado y en ejecución con `ollama serve`, y el modelo elegido debe estar descargado con `ollama pull <modelo>`), con los servidores locales **llama.cpp** (`llama-server`), **LM Studio** y **vLLM**, que hablan por HTTP con `127.0.0.1`, y con los CLIs **claude**, **codex** y **gemini**, que usan tu propio inicio de sesión (ver «Motores CLI: claude, codex y gemini»).

Las teclas del chat (enviar, cancelar, copiar, aprobar, revisar, editores) están en la [referencia de teclas](#referencia-de-teclas-por-vista).

**La línea de espera.** Mientras no llega ningún byte de la respuesta, la última línea de la conversación dice a quién se espera: `waiting for the model…` (pasados 3 s sin respuesta, `still waiting for the model…`), `running <herramienta>…` mientras una herramienta corre, o `waiting for your answer…` mientras hay un aviso de aprobación abierto. Con un servidor local (Ollama, llama.cpp, LM Studio, vLLM) la línea de espera larga añade los segundos que lleva el reloj de la petición y su límite, por ejemplo `still waiting for the model… 45s (gives up at 120s)`; en cuanto el servidor empieza a responder (aunque sea solo con las cabeceras, o con texto que lazarobox retiene), el límite mostrado pasa a ser el de inactividad, 60 s desde la última lectura que lazarobox conoce (por ejemplo `gives up at 73s`), con hasta 1 s de margen por abajo, y se recorta a los 15 min del turno entero; una excepción conocida: en el reintento sin herramientas, los primeros segundos de la nueva petición todavía muestran el límite anterior; los segundos se cuentan desde el aviso de lentitud del reloj de la petición, empiezan de nuevo con cada petición que sigue a una herramienta y solo se muestran mientras la línea espera al modelo (bajo un aviso de aprobación o con una herramienta en marcha la línea no lleva segundos). Con claude, codex y gemini no se muestran segundos ni límite: su límite de inactividad (300 s) se reinicia con cada lectura, que lazarobox no ve desde el panel. En un panel estrecho la línea se acorta (primero se omite el límite, luego los segundos) y nunca cambia de altura. Con un aviso de aprobación abierto, una tecla que no sea `y`, `n`, `p`, Esc ni Ctrl+C, y un pegado, no llegan al compositor: se muestra el aviso `Answer the pending confirm first`, y una respuesta que llega antes de que el aviso pueda tomarla nunca aprueba nada: en un aviso normal (`y`, `n` o Esc) muestra `Prompt just opened: answer again in a moment`; en la revisión de un lote lo muestran `n` y Esc, mientras que `y` conserva su propia pista en la vista y no muestra ese aviso.

Mientras hay un bloque de razonamiento en curso, la línea de espera no se dibuja: ninguna de estas etiquetas aparece hasta que el razonamiento termina (el razonamiento cuenta como primer byte).

**La carpeta del chat.** Las herramientas (leer, buscar, escribir, ejecutar, git) trabajan dentro de una sola carpeta, la _carpeta del chat_:

- Empieza en la carpeta actual del panel **con foco** en el momento de pulsar `Ctrl+Espacio` y `c`. Un `cd` posterior en un shell no la mueve: se cambia con el selector al abrir el chat o con `/cd` (más abajo).
- Los CLIs (**codex**, **claude**, **gemini**) corren en una carpeta privada propia (`cli-cwd`; con gemini conectado, una carpeta `work` por turno) y llegan al proyecto solo por las herramientas de lazarobox. Pedirle al modelo que haga `cd` no sirve de nada.
- Con la carpeta del chat en `$HOME`, una carpeta superior o `/`, la herramienta `run_command` del modelo no ejecuta nada (`where commands cannot run`). Con un motor en la nube, además, todo comando de tu panel en modo `run` pide confirmación (`the chat's folder is your home or /`).
- Si lanzas lazarobox desde rofi o un lanzador de escritorio, arranca en `$HOME`: al abrir el chat aparece el selector de carpeta y eliges el proyecto sin salir de lazarobox.

#### El selector de carpeta y `/cd`

Al abrir un chat, si su carpeta es **amplia o desconocida** (`$HOME`, un ancestro de `$HOME` como `/home`, `/`, una carpeta del sistema o fuera de `$HOME`, o un panel que no ha informado de su carpeta) aparece el selector antes de la lista de conversaciones. Con una carpeta de proyecto el chat se abre como siempre. Ninguna carpeta se elige sin que pulses una tecla, tampoco la actual ni la última usada.

Las herramientas de lectura del chat llegan a `$HOME` y, en WSL, a las unidades de Windows (`/mnt/c`, `/mnt/d`…, las que `/proc/mounts` da como drvfs). En una unidad se puede leer todo salvo las carpetas de sistema de Windows (`Windows`, `Program Files`, `Program Files (x86)`, `ProgramData`, `$Recycle.Bin`, `System Volume Information`, `Recovery`, lo que deja una actualización de Windows (`Windows.old`, `$Windows.~BT`, `$Windows.~WS`, `$WinREAgent`), y `pagefile.sys`, `hiberfil.sys` y `swapfile.sys`), los perfiles de otros usuarios (solo tu perfil y `Public`) y, dentro de esos dos, `AppData`, `NTUSER.DAT*` y las mismas carpetas y ficheros secretos que en `$HOME` (`.ssh`, `.aws`, `.env`…), sin distinguir mayúsculas. También se rechaza cualquier nombre corto de DOS (un `~` seguido de un dígito, como `PROGRA~3`), porque drvfs lo resuelve a la carpeta larga; un fichero tuyo llamado así (`copia~1.txt`) tampoco se lee. Tu perfil se averigua al arrancar con `cmd.exe /d /c echo %USERPROFILE%`; mientras no responde, o si falla, solo se lee `Public`. Una carpeta de proyecto en una unidad (`/mnt/c/Users/<tú>/Documents/app`) vale como carpeta del chat; la raíz de la unidad, `Users` y la raíz de tu perfil son amplias, como `$HOME`, y solo se aceptan escritas. Escribir, ejecutar comandos (`run_command`) y usar git en una carpeta de una unidad necesita tu permiso: justo después de elegirla en el selector, confirmar un `/cd` o reanudar una conversación en ella, el chat pregunta `Allow writes, commands and git in <carpeta>? (y/n)`. Solo una `y` minúscula sin modificadores lo concede; cualquier otra respuesta deja el chat en solo lectura, y cada escritura, comando o verbo de git responde `path not available: the chat's folder <carpeta> is on a Windows drive, where writes, commands and git need your permission; ask the user to run /cd <carpeta>`. El permiso cubre esa carpeta y sus subcarpetas, vive en memoria hasta que cierras la aplicación y se pierde al cambiar de carpeta: no se guarda con la conversación, así que al reanudarla se pregunta otra vez, y un chat nuevo tampoco lo hereda. `/cd` a la carpeta actual vuelve a preguntar mientras no lo hayas concedido. Nunca se pregunta en una carpeta amplia (la raíz de la unidad, `Users`, la raíz de tu perfil), donde no se escribe ni se ejecutan comandos ni git, ni mientras el chat está ocupado; el modelo no puede abrir la pregunta ni contestarla. Con permiso siguen valiendo las mismas reglas que en `$HOME` (`.git/`, `node_modules/`, `.env`…), y los comandos y git corren en esa carpeta dentro de la misma jaula que en `$HOME`, que tampoco acepta como raíz la de la unidad, `Users`, ningún `Users/<nombre>`, las carpetas de sistema de Windows ni un nombre corto de DOS, sin distinguir mayúsculas. Cada comando y cada `git add` o `git commit` te sigue preguntando como en `$HOME`. En drvfs, `git init` deja `core.filemode=false`. Fuera de `$HOME` y de las unidades nada cambia: si el chat se abrió en una carpeta así y cierras el selector con `Esc`, el chat se queda en ella y avisa con `the file tools cannot read <carpeta>: it is outside your home folder; move the project into your home folder, or use /cd with a folder inside it`; mueve el proyecto a tu carpeta personal o cambia con `/cd` a una carpeta dentro de ella (`/cd` rechaza las de fuera). Si el modelo intenta leer una base de datos SQLite, la herramienta responde que no es texto y le sugiere proponer un comando `sqlite3` en tu panel; como cualquier otro comando, espera a que lo revises y pulses Enter.

Candidatos, cada uno una vez: la carpeta en la que estabas al abrir el chat, la última carpeta usada, la raíz git de los paneles de la pestaña, las carpetas recientes del historial y el último cwd de shell. Solo la primera puede ser `$HOME`: cuando el panel desde el que abres el chat está en `$HOME` (o en una carpeta amplia que el selector acepta escrita, como `/home`), esa carpeta es la primera fila, marcada `current ⚠` y preseleccionada, con un aviso de lo que implica: en una carpeta amplia las herramientas del chat no escriben, no ejecutan comandos (`run_command`) ni usan git, con cualquier motor. Un solo Enter te deja donde estás; la última carpeta usada pasa a la segunda fila. `/`, las carpetas del sistema y las de fuera de `$HOME` nunca son fila, y el selector que se abre al reanudar una conversación no la tiene. Como mucho 12 filas. Si no hay ninguno, queda solo el campo de ruta.

Las teclas del selector están en [«Referencia de teclas por vista»](#referencia-de-teclas-por-vista).

Una ruta rechazada (`folder not found`, `not allowed`) deja el selector abierto con el texto y el motivo. `/` se rechaza siempre, igual que las carpetas del sistema; `$HOME` se acepta solo si lo escribes o pulsas Enter sobre la fila `current`. Una tecla mantenida pulsada edita pero nunca decide (salvo `Esc`, que cancela). Mientras se comprueba la carpeta al abrir el chat (hasta 3 s si el disco va lento) el chat ignora teclas y pegados, y las acciones de nota, resumen, etiquetas, memoria, ejecutar en panel y aprobación responden `Choose the chat folder first`.

Avisos del selector y de `Tab` en `/cd`: `still looking for folders` (aún se buscan candidatos), `no matching folder` (nada completa) y `folder check is busy, try again` (una comprobación anterior sigue en el disco). Si la carpeta que eliges está ocupada por otra acción, el selector se queda abierto con el motivo.

**`/cd <carpeta>`** cambia la carpeta de un chat ya abierto. Es un comando tuyo: no llega al modelo, funciona aunque no haya motor y pide confirmación con `y` (cualquier otra tecla cancela y el texto se queda en el mensaje). `Tab` completa la ruta (ver la referencia de teclas). Para enviar de verdad un mensaje que empieza por `/cd`, escribe `//cd`.

- Se rechaza mientras haya una aprobación pendiente, un comando corriendo, el modelo respondiendo, escrituras en lote por revisar, una nota guardándose, un editor de nota o resumen abierto o un mensaje esperando para enviarse.
- Una `y` mantenida nunca confirma. Un `Enter` pulsado justo después del que envió `/cd` cuenta como la misma tecla mantenida (500 ms) y no cancela; `Esc` o `n` cancelan siempre.
- Al cambiar de carpeta se rehacen el _system prompt_ y la sesión de herramientas, y la memoria (engram) pasa al proyecto nuevo. El modelo recibe una vez el aviso del cambio.
- La carpeta se guarda con la conversación en `chat.db` (columna `folder`: se guarda la **ruta**; sin historial no se guarda nada). Al reanudar una conversación vuelve a su carpeta si sigue siendo válida; si no existe, no está guardada o es amplia, se muestra el selector sobre la conversación y `Esc` mantiene la carpeta del panel.

**Cuando el `cd` del modelo sale de la carpeta del chat.** Si un comando que el modelo ejecutó en un panel (`run_in_pane`) y que la propia aplicación ejecutó fue un `cd` que dejó el panel en una carpeta fuera de la del chat, el chat pregunta, al acabar la respuesta, si su carpeta se mueve también allí: la misma confirmación que `/cd` (`Change folder?`, `y` para moverla, cualquier otra tecla la mantiene), con la nota `a command the model ran moved the pane here`. Solo cuenta la carpeta que el sistema da para el panel, no la que anuncia un programa. Un `cd` a una subcarpeta de la carpeta del chat no pregunta nada, y uno que vuelve dentro tampoco: anula el anterior. Si el chat está ocupado al acabar la respuesta (una aprobación, un mensaje en cola que sale como siguiente turno, escrituras preparadas), pregunta al final de la siguiente respuesta. Una carpeta que no puede ser la del chat no se pregunta. Tras `n` ese mismo `cd` no vuelve a preguntarse; lo que estuvieras escribiendo se queda en el cuadro de mensaje. Un comando que el chat solo escribió en el panel y terminaste tú con `Enter` no pregunta. Un cambio que no puede seguir tras `y` dice `folder not changed: <motivo>`.

**Perfiles y prompts:** `profile = "analyst"` o `"programmer"` (por defecto) en `[ai]`, o la fila Profile del menú de IA, elige el _system prompt_ integrado. Puedes sustituirlo con `~/.config/lazarobox/prompts/<perfil>/<tarea>.md` (después `general.md`; máx. 16 KiB). El prompt incluye un bloque de contexto del workspace (proyecto, rama, directorio relativo, SO, shell y fecha; nunca rutas absolutas ni contenido); se desactiva con `context = false` o la fila Context del menú.

**Aviso al terminar:** `notify` en `[ai]` (o la fila Notify de la sección Settings del menú, que recorre los valores con `h`/`l`) avisa cuando una respuesta termina por sí sola y no la estás mirando (otro panel, pestaña o ventana sin foco). Una cancelación tuya nunca avisa. Valores:

| Valor       | Qué hace                                                                                                          |
| ----------- | ----------------------------------------------------------------------------------------------------------------- |
| `"off"`     | Nada (por defecto).                                                                                               |
| `"bell"`    | Solo la campana del terminal (BEL).                                                                               |
| `"desktop"` | Solo una notificación de escritorio con `notify-send`. Si no está disponible o falla, suena la campana.           |
| `"auto"`    | Siempre la campana **y**, si hay `DISPLAY` o `WAYLAND_DISPLAY` y `notify-send` está en el `PATH`, la notificación. |

```toml
[ai]
notify = "auto"
# local_only = false
```

Los valores antiguos siguen valiendo: `true` equivale a `"auto"` y `false` a `"off"`. La campana sola depende de cada terminal (el tuyo puede tener el sonido apagado, o tmux / zellij pueden filtrarla), por eso existe la notificación de escritorio.

La notificación de escritorio se ejecuta con `notify-send` (título `lazarobox`; el texto es fijo y solo nombra el panel: `Answer ready in pane N` o `Turn failed in pane N`, nunca la respuesta). Cómo funciona:

- **Se comprueba una vez al arrancar, en segundo plano, y otra vez con `t`.** La comprobación mira la sesión (display, bus), busca `notify-send` y los reproductores de sonido en el `PATH` de login que ya usan los CLIs (nunca el directorio actual), y guarda el resultado. Ningún aviso espera nunca a esa comprobación: si todavía no ha terminado (o falló), el escritorio y el sonido cuentan como no disponibles para ese aviso y, en modo `"desktop"`, suena la campana. Una herramienta instalada después de arrancar se ve tras pulsar `t` o reiniciar. Una comprobación lenta o antigua nunca pisa a una más reciente, y si la comprobación falla por un error interno, `t` lo dice (`the check failed`) y vuelve a comprobar.
- **Sin shell**, con un vector de argumentos, fuera del hilo de la interfaz, sin dejar procesos zombi. Lo que se ejecuta es la ruta real comprobada (con el nombre original como `argv[0]`), y justo antes de ejecutarla se vuelve a comprobar que sigue siendo de confianza; si ya no lo es, cuenta como no disponible.
- **Confianza en el `PATH`:** se ignora un `notify-send` (o un reproductor) bajo `/tmp` o `/var/tmp`, o cuyo fichero o carpeta se pueda escribir por grupo u otros, y se sigue con la siguiente entrada del `PATH`.
- **Entorno depurado:** el proceso hijo solo recibe `PATH`, `HOME`, `USER`, `LOGNAME`, `LANG`, `LANGUAGE`, `LC_*`, `DBUS_SESSION_BUS_ADDRESS`, `DISPLAY`, `WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`, `XAUTHORITY`, `XDG_CURRENT_DESKTOP`, `XDG_SESSION_TYPE`, `XDG_DATA_DIRS`, `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, `XDG_CONFIG_DIRS`, `PULSE_SERVER`, `PULSE_RUNTIME_PATH`, `PIPEWIRE_RUNTIME_DIR` y `PIPEWIRE_REMOTE`; ninguna otra variable (claves de API, tokens).
- **Solo con sesión de escritorio:** `DISPLAY` o `WAYLAND_DISPLAY`, y un bus de sesión (`DBUS_SESSION_BUS_ADDRESS` o el socket `$XDG_RUNTIME_DIR/bus`). Por SSH no está disponible: solo si `SSH_CONNECTION` o `SSH_TTY` está definida **y** no hay `WAYLAND_DISPLAY` ni un `DISPLAY` local (`:N`, sin host); así una variable de SSH heredada por un servidor tmux local no desactiva el escritorio, y un `DISPLAY` reenviado (`localhost:10.0`) sí cuenta como remoto.
- **Límites de tiempo:** 2 s por programa (`notify-send` o cada reproductor; pasado el límite se mata y cuenta como fallo), 4 s el envío completo, 12 s la cadena de sonido (cabe cada reproductor, para poder explicar por qué falló cada uno) y 3 s la comprobación de `t`.
- **Una ráfaga no apila procesos:** solo hay un envío en curso a la vez, un sonido a la vez y una prueba a la vez; los que llegan mientras tanto se descartan. En `"auto"` la campana sí suena en cada respuesta; en `"desktop"`, un envío descartado, no disponible o fallido hace sonar la campana (también si la tarea del envío muriera por un fallo interno).
- Al salir, lazarobox espera como máximo 1 s a los hilos bloqueados.

**Sonido propio:** en `"auto"` y `"desktop"`, lazarobox reproduce además un sonido (`[ai] notify_sound = true`, por defecto; fila Sound de la sección Settings del menú), porque un demonio como dunst no suena por sí mismo. Prueba, por orden, `canberra-gtk-play -i message-new-instant`, después `pw-play <fichero>` y después `paplay <fichero>`, con cada uno de los ficheros que existan de `/usr/share/sounds/freedesktop/stereo/message-new-instant.oga` y `complete.oga`. Solo cuenta como éxito una salida con código 0 dentro de los 2 s: un reproductor que sigue ejecutándose pasado el límite se mata y se pasa al siguiente candidato (igual que ante un error al arrancar o una salida con fallo). Si ninguno funciona, no hace nada. En modo `"desktop"`, si `notify-send` no está disponible suena la campana y el sonido propio también puede sonar: se solapan, es esperado. Mismas reglas que `notify-send`: sin shell, entorno depurado, confianza del `PATH` y nada por SSH o sin sesión.

**Probar la configuración:** en la fila Notify (o Sound) de la sección Settings del menú, `t` vuelve a comprobar la máquina y lanza ahora mismo un aviso con el modo y el sonido que muestra la fila (aunque no estén guardados y sin importar el foco; el texto es `Test notification`). Solo una prueba a la vez (mientras corre, el pie dice `test running`). El pie de esas filas (hasta la siguiente tecla) dice qué pasó: `sent: bell + desktop + sound (pw-play)` (con el reproductor que funcionó), o por qué no, por ejemplo `desktop unavailable: no notify-send on PATH`, `no session bus`, `SSH session`, `notify-send on PATH is untrusted (...)` o `no sound: no player worked (canberra-gtk-play: still running after 2 s, killed, ...)`.

Para cerrar el panel: `Ctrl+Espacio`, `w`, `q`. La respuesta se muestra mientras se genera; si el modelo "piensa" (por ejemplo `qwen3`), la barra de estado muestra un indicador `thinking` y el razonamiento queda en un bloque aparte.

**Motor y modelo:** el chat usa la tarea `chat`. Se elige en el menú de IA (`Ctrl+Espacio` y `m`) o a mano en `config.toml`:

```toml
[ai.tasks.chat]
engine = "ollama"
model = "llama3.2"   # o cualquier modelo que tengas descargado
```

Si la tarea `chat` no tiene motor propio, usa el motor general (`[ai]`). El panel indica qué falta cuando no hay motor, no está en marcha o no está soportado.

**Compactación del historial:** cuando un chat largo desborda la ventana del modelo, lazarobox resume lo que sale con un modelo y lo envía como bloque inerte en lugar de perderlo. El resumen nunca va a un motor que no hayas elegido: usa la tarea `summarize` solo si la fijas explícitamente en `[ai.tasks.summarize]`; si no, usa el motor y el modelo del chat (nunca el general). Cuesta una llamada extra cada pocos envíos; `[ai.chat] compaction = "off"` la desactiva y queda el aviso de que los mensajes antiguos no se envían (por defecto `"auto"`; cualquier otro valor es un error de configuración).

```toml
[ai.chat]
compaction = "off"   # "auto" (por defecto) | "off"
```

**Privacidad:**

- Con **Ollama**, **LM Studio**, **llama.cpp** y **vLLM** todo es local: el chat solo habla con `127.0.0.1` en el puerto habitual de cada servidor (11434, 1234, 8080 y 8000, o el de `[ai.servers]`) y no envía credenciales (la memoria opcional de engram tiene su propia sección más abajo).
- Con **claude, codex y gemini** la conversación (tus mensajes, el prompt del perfil y, si la activas, la memoria del proyecto) **se envía al proveedor** del CLI, con tu cuenta y bajo sus condiciones. lazarobox no lee ni copia tus credenciales.
- Las conversaciones se guardan en un `chat.db` **sin cifrar**, texto plano con permisos `0600`, en `$XDG_DATA_HOME/lazarobox/chat.db` (por defecto `~/.local/share/lazarobox/chat.db`). Para borrarlas todas, cierra lazarobox y elimina ese archivo (y los auxiliares `chat.db-journal` si existen). Una conversación se borra por separado desde la lista (`d`, luego `y`).
- El razonamiento del modelo se muestra en el panel pero **nunca** se guarda en `chat.db` (ver «Historial de conversaciones»).

Límites de esta versión:

- `opencode` se detecta, pero aún no tiene adaptador de chat. El menú lo marca con `detected · not in chat yet` y no deja elegirlo.
- El chat con `llama.cpp` (`llama-server`) está probado con respuestas grabadas de un servidor real; `lmstudio` y `vllm` usan el mismo formato (`/v1/chat/completions` con SSE) pero aún no se han grabado ni probado con un servidor real. Ninguno de los tres muestra razonamiento; `lmstudio` y `vllm` tampoco ofrecen herramientas al modelo (las de `llama.cpp` se describen en «Herramientas con llama.cpp»).
- Las etiquetas extra de una conversación vuelven en orden alfabético al reabrirla.

### Ejecutar un comando desde el chat

El modelo ejecuta los comandos él mismo: se le indica que llame a una herramienta para cada comando, que nunca imprima uno para que lo copies, y el flujo es el mismo en cualquier modo de aprobación y con cualquier motor.

1. El modelo pide ejecutar un comando. Por defecto (`ask`) se abre una confirmación sobre el compositor con el comando exacto, el panel de destino y las teclas `y run it · n cancel · p next pane`.
2. Pulsas `y`. lazarobox escribe el comando en el panel, pulsa Enter una vez, espera a que termine y devuelve su salida al modelo, que sigue solo: nunca envías la salida ni un mensaje para continuar. Algunos motivos hacen que `y` solo la escriba, sin Enter (ver [modo `run`](#modo-run) para la lista, y macOS más abajo); entonces las teclas dicen `y type it (no Enter)` y el motivo se muestra antes de que pulses `y`.
3. En modo `run` una lista corta de comandos de solo lectura se salta la confirmación y se ejecuta al instante (ver [Corre solo](#modo-run)); cualquier otro comando sigue pidiendo confirmación.

Tres casos de ese flujo:

- **Un comando que pide una contraseña (`sudo`).** El chat muestra `pane N: waiting for your input in the pane; type it there (it is never sent to the chat)`. Escribes la contraseña en el panel; nunca llega al modelo, y el chat sigue cuando el comando termina. Si pasan 5 minutos sin que escribas nada, la espera termina (ver «Salida que ve el modelo»).
- **Un comando que sigue en marcha tras 30 s.** El modelo recibe `still running` con la salida hasta ese momento, el chat continúa, el comando sigue corriendo en el panel y, cuando termina, su salida final llega sola al modelo. No se vuelve a lanzar.
- **macOS.** Allí `y` solo escribe el comando, sin Enter, y dice por qué antes de que pulses: `the pane's directory cannot be read on this system`. La carpeta del panel se lee mediante `/proc`, que macOS no tiene, así que lazarobox no puede comprobar que el panel sigue donde estaba; pulsas Enter tú.

Un bloque de shell que el modelo imprima igualmente es texto normal: no se ejecuta nada. Cuando la última respuesta de un chat termina con uno (` ```bash `, `sh`, `shell` o `zsh`), una pista bajo el bloque, `Ctrl+Space e  type in pane`, ofrece tu propia combinación: `Ctrl+Space` y después `e`, que solo escribe el comando del bloque en un panel y nunca pulsa Enter. Funciona con cualquier motor, porque lee el bloque de la respuesta y no necesita nada del modelo.

`e` abre una confirmación sobre el compositor: `type in pane N (<cwd>)`, el comando exacto y las teclas. El destino es el panel de shell de la pestaña actual que usaste por última vez; un chat o un panel de otra pestaña nunca es destino.

| Tecla     | Acción                                                                 |
| :-------- | :--------------------------------------------------------------------- |
| `y`       | Ejecuta el comando de un modelo en el panel de destino con un Enter, en todos los modos, salvo que se dé un motivo (ver más abajo); entonces solo lo escribe y **no pulsa Enter**. La confirmación de un bloque de la respuesta (`e`) solo escribe. |
| `n` / `Esc` | Rechaza. No se escribe nada.                                         |
| `p`       | Pasa el destino al siguiente panel de shell de la pestaña (da la vuelta al llegar al último). |
| `Ctrl+C`  | Cancela la respuesta en curso y rechaza.                               |

Cualquier otra tecla se descarta mientras la confirmación está abierta, y una tecla mantenida o un pegado nunca la responden. Con `e`, o cuando `y` solo puede escribirlo, revisas la línea escrita en tu propia shell y la ejecutas tú con Enter. Un comando de varias líneas se envía como un único pegado entre marcadores (_bracketed paste_), de modo que la shell lo muestra como un búfer editable; si la shell no pidió _bracketed paste_, un comando de varias líneas se rechaza. Un panel que ejecuta una aplicación a pantalla completa (un editor, un paginador) se rechaza, y el comando se vuelve a comprobar al pulsar `y`: los caracteres de control y las secuencias de escape hacen que se rechace, nunca se limpian.

No existe «permitir siempre». Para desactivar la función, pon `enabled = false` en `[ai.tools]` de `config.toml`, o cambia la fila **Tools** del menú de IA (activada por defecto); la pista y la combinación de teclas desaparecen entonces. El menú solo escribe `ai.tools.enabled` y `ai.tools.approval`; nunca toca `[ai.mcp.*]`.

**Rutas que rechazan las herramientas de lectura.** Todo lo que quede fuera de `$HOME`, `~/.ssh`, `~/.gnupg`, las carpetas de credenciales de otros CLIs (y `~/.password-store`), `~/.config/gh`, `~/.config/gcloud`, los llaveros de `~/.local/share/keyrings`, las carpetas y archivos de tokens de los conectores MCP (`~/.google_workspace_mcp`, `~/.clasprc.json`, `~/.config/mcp-gsc`), las propias carpetas de lazarobox `~/.config/lazarobox` (contiene `config.toml` y `secrets.toml`, los valores de tus servidores MCP) y `~/.local/share/lazarobox` (historial del chat, engram, caché de actualizaciones) y, a cualquier profundidad, `.env`, `.env.*`, `.envrc`, `.netrc`, `.git-credentials`, `.pgpass`, `.npmrc`, las claves privadas SSH con sus nombres por defecto (`id_rsa`, `id_dsa`, `id_ecdsa`, `id_ecdsa_sk`, `id_ed25519`, `id_ed25519_sk`; los archivos `.pub` siguen siendo legibles), `credentials.json`, `token.json`, cualquier archivo `*.pem` o `*.key` (también un certificado público en un archivo `.pem`, porque el nombre no permite distinguirlo de una clave), `client_secret*.json`, `service-account*.json` y los historiales de shell o de REPL (`.bash_history`, `.zsh_history`, `.zhistory`, `fish_history` de fish, `.python_history`, `.node_repl_history`, `.psql_history`, `.mysql_history`, `.sqlite_history`). `.envrc` y `.npmrc` se rechazan a cualquier profundidad a propósito, porque un archivo de proyecto puede contener un token. La lista es de mejor esfuerzo, no completa: un secreto en un archivo con otro nombre no se detecta, y las carpetas movidas con `GH_CONFIG_DIR` no se siguen. Las carpetas de configuración y de datos de lazarobox las pasa a la política el entorno de ejecución de las herramientas, así que siguen a `XDG_CONFIG_HOME` y `XDG_DATA_HOME`. Las raíces se leen una vez por llamada, de modo que una carpeta de secretos creada mientras corre una llamada no queda cubierta por esa llamada.

**Nombres omitidos.** `list_dir` y `find_dir` omiten cualquier nombre, o cualquier ruta unida en `find_dir`, que la censura de secretos modificaría (claves `sk-...`, `Bearer ...`, `token=...` y similares), de modo que un listado nunca muestra media clave y una consulta no puede sondear una. También puede coincidir un nombre inofensivo (`sk-learn-extras`). Cuando se omitió algo, el resultado termina con `[some names omitted: they look like secrets]`, sea cual sea la consulta.

Los enlaces no sirven para esquivarlo: la ruta se juzga tal como se pidió y ya resuelta, y la carpeta REAL que hay tras una carpeta de secretos también se rechaza, así que con `~/.ssh -> ~/dotfiles/ssh` no se puede leer ni `~/.ssh/id`, ni `~/dotfiles/ssh/id`, ni un segundo enlace como `~/foo -> ~/dotfiles/ssh`. Un enlace directamente en `$HOME` con el nombre de un archivo excluido (`.env`, `.netrc`, un archivo de historial...) protege su destino del mismo modo. Límite conocido: un enlace así más profundo que `$HOME`, cuyo destino tenga un nombre corriente, solo se detecta por el nombre con que se pidió; los enlaces duros aún no se detectan (previsto para el entorno de ejecución de las herramientas). Un `$HOME` que se resuelva a `/` o a una carpeta del sistema (`/home`, `/Users`, `/usr`, `/var`, `/etc`, `/opt`, `/tmp`, `/bin`, `/lib`, `/proc`, `/sys`, `/dev`, `/run`, `/mnt`, `/media`, `/srv`, `/sbin`, `/boot`, `/lib64`, `/private`, `/System`, `/Library`, en cualquier combinación de mayúsculas y minúsculas) se rechaza, y también se rechaza toda llamada cuando no se puede leer `$HOME` o una carpeta de secretos. `/root` es un home válido. Cada argumento está limitado a 4096 bytes.

```toml
[ai.tools]
enabled = true
approval = "ask"
```

#### Modo de aprobación

Por defecto, cada comando que un modelo pide ejecutar necesita tu `y` (`approval = "ask"`), y `y` lo ejecuta en todos los modos (ver el flujo de arriba); las teclas dicen `y run it · n cancel · p next pane`. Cuando `y` solo puede escribirlo (los casos, en el [modo `run`](#modo-run)), las teclas dicen `y type it (no Enter) · n cancel · p next pane` y el motivo se muestra antes de pulsar `y`. `auto` se eliminó: un `config.toml` que aún lo dice se lee como `ask` y se reescribe una vez (ver la clave `approval` más abajo). Las lecturas y todo lo demás conservan su aprobación habitual.

- Cambia entre `ask` y `run` en el chat enfocado con `Ctrl+Space` y después `a` (también funciona mientras hay una aprobación esperando, que sigue esperando). Una línea de sistema en el chat indica qué modo está activo.
- Un chat en modo run lleva una insignia roja ` RUN `, o ` RUN+A ` mientras la aplicación automática está activa, arriba a la derecha de su panel, tenga el foco o no. En modo `ask`, o con las herramientas apagadas, no se dibuja nada.
- `approval = "ask"` o `"run"` en `[ai.tools]` fija el modo con que empieza un chat; cualquier otro valor vuelve a `ask` con un aviso al arrancar. `"auto"` se eliminó: un archivo que aún lo dice se lee como `ask`, lazarobox reescribe ese único valor a `"ask"` una vez al arrancar (los comentarios y el resto de bytes se conservan) y muestra un aviso, `config: ai.tools.approval: "auto" was removed; the file now says "ask"`, que no vuelve a salir. Si no puede escribir el archivo, el aviso dice por qué (`config: ai.tools.approval: "auto" was removed; using "ask" (the file was not changed: <reason>)`) y se repite en cada arranque. Un archivo con otro problema no se reescribe. El modo de un chat dura lo que dure su conversación: abrir otra conversación de la lista, o empezar una nueva, vuelve al valor configurado. El cambio con la tecla nunca escribe el archivo, y un `config.toml` modificado solo llega a los paneles y las conversaciones que se abran después.
- `run` también permite pulsar `a` en la revisión de un lote que propuso tu propio chat para activar la aplicación automática de esa conversación (ver el modo `run`); el archivo nunca la activa. Las plantillas de entorno, los archivos de compilación, las carpetas de unidad y los demás casos de arriba siempre piden confirmación.
- `review_always = ["docs/**", "*.sql"]` en `[ai.tools]` (opcional) lista patrones glob, relativos a la carpeta del chat, de archivos que mantienen un lote en revisión aunque la aplicación automática esté activa: `*` se queda dentro de una carpeta, `**` cruza carpetas y no se distingue entre mayúsculas y minúsculas (`docs/*.md` coincide con `DOCS/Plan.MD`). Un lote con un archivo que coincide abre la revisión, y la aplicación automática sigue activa para los siguientes lotes. Solo añade a los casos incorporados (plantillas de entorno, archivos de compilación, diffs gruesos...): no puede quitarlos. Un patrón no válido (absoluto, con `..`, con llaves) se avisa una vez como problema de configuración (`ai.tools.review_always: "<pattern>": <reason>`) y se ignora. Los patrones se leen cuando se pregunta por un lote, así que un cambio guardado se aplica al siguiente lote. Una configuración sin la clave se lee como antes.
- La fila **Approval** del menú de IA (después de **Tools**, antes de **Hugging Face**) alterna entre `ask` y `run` con `h`/`l`, y `s` escribe `approval` en `[ai.tools]`, aunque sea igual al valor por defecto. No tiene efecto inmediato: un chat abierto y una aprobación pendiente conservan su modo, y el valor guardado llega a los paneles que se abran después y al siguiente cambio de conversación, como una edición del archivo.
- El modo nunca responde una aprobación que ya está esperando, y una llamada que llega mientras otra espera se deniega (`another approval is pending`), salvo una lectura o una búsqueda que el modo responde sin preguntar (en `run`, ver más abajo; una lectura de un motor local fuera de la carpeta del chat en `ask`), que se ejecuta, o se rechaza, como lo haría sin nada esperando.

Riesgos residuales de un comando que solo se escribe, sin Enter (diseño D18):

- Un comando escrito cae detrás del texto que la shell aún tenga en la línea, por ejemplo uno que dejaste a medias en un panel sin foco: el texto escrito se añade a él. lazarobox pregunta antes cuando escribiste algo en ese panel (ver arriba), pero no puede ver el texto que llegó a la línea de cualquier otro modo.
- Un programa que actúa con la entrada sin Enter (el modo vi de readline o zle en estado normal, un paginador, una TUI fuera de la pantalla alternativa) puede reaccionar al texto escrito. _Bracketed paste_ hace que readline y zle lo inserten literalmente; sin él solo se escriben líneas sueltas.
- La comprobación del primer plano no ve un comando interno de la shell que lea tu entrada (`read`, `select`): la shell sigue siendo el proceso en primer plano, así que el texto se escribe en lo que ese comando esté esperando.
- La comprobación del primer plano ocurre justo antes de la escritura; un programa que arranque en esos microsegundos no queda cubierto.
- Un modelo aún puede escribir un comando destructivo que luego ejecutes por reflejo. La insignia, la fila de la herramienta con el comando exacto y la línea de sistema son las mitigaciones, y `ask` sigue siendo el valor por defecto.

#### Modo `run`

En modo **run** un comando de solo lectura de la lista de «Corre solo» más abajo (búsqueda, navegación y, con un motor en la nube, más) se escribe **y se ejecuta con Enter** sin preguntar, lazarobox espera a que termine y devuelve su salida al modelo. Cualquier otro comando pide confirmación (`y run it · n cancel · p next pane`), y con `y` lazarobox lo escribe, pulsa Enter, espera a que termine y devuelve su salida al modelo, igual que un comando que corre solo: `y` es tu permiso, también en `ask`. `run` es opt-in (`approval = "run"` o el ciclo `Ctrl+Space`, `a`) y `ask` sigue siendo el valor por defecto.

![rg se ejecuta solo dentro de la carpeta del chat y su salida vuelve al modelo](docs/assets/run-search.gif)

![cd .. sale de la carpeta del chat, así que pide confirmación; con n se rechaza](docs/assets/run-outside.gif)

**Con `y` se ejecuta.** El comando corre como uno que va solo: un Enter, la salida recortada a 8 KiB (las 100 primeras y las 100 últimas líneas), y un comando que sigue en marcha tras 30 s deja de esperarse y se sigue hasta que termina (ver las reglas de salida más abajo). No cuenta para el límite de cinco comandos sin confirmar por turno. `y` solo lo escribe, sin Enter (la confirmación lo dice con `y type it (no Enter)` y muestra el motivo antes de pulsar `y`), y la línea del chat dice por qué (`not run: …`), cuando:

- la conversación leyó texto de GitHub (`auto-run is off: this conversation read GitHub text`);
- el comando ocupa varias líneas (`a multi-line command is typed, not run`);
- no se puede leer el directorio del panel, como en macOS (`the pane's directory cannot be read on this system`);
- el panel ya ejecuta otro comando, o tiene una línea a medio escribir que el Enter ejecutaría con él;
- el locale no es UTF-8 y el comando tiene caracteres no ASCII;
- al escribir, el panel ya no está en el mismo directorio o ejecuta un programa.

Al modelo le llega `NOT RUN YET` con el motivo (por ejemplo, que el panel tiene una línea a medio escribir), para que no dé el comando por hecho, y la fila del resultado dice `typed, not run`, no `ok` a secas.

Cuando un turno termina con un comando escrito y no ejecutado, el panel añade `waiting for you: press Enter in pane N to run it; the chat goes on when it finishes` (el número de panel, nunca el comando; donde la línea escrita no se puede seguir, porque la carpeta del panel no es legible (como en macOS) o el chat es del orquestador, dice `waiting for you: press Enter in pane N to run it, then send a message to go on`). Si después pulsas Enter exactamente sobre esa línea (ninguna otra tecla, pegado ni rueda en el panel desde que se escribió, y la línea estaba vacía antes), el chat sigue el comando con la detección de fin y el límite de 10 s del modo `run` y continúa solo: el modelo recibe una nota fija, enviada como mensaje de usuario, de que lo ejecutaste más la salida del panel, envuelta, acotada y redactada como en el modo `run` (el estado de salida no se conoce). Si se siguen varios comandos de un mismo chat, una sola nota lleva todas las salidas cuando termina el último. Terminar la espera siempre deja una línea y no envía nada: un tiempo agotado (`pane N: the command did not finish in 10 s; send a message to go on`), escribir en el panel mientras tanto, un programa a pantalla completa, Esc o un mensaje nuevo (`stopped waiting for the command in pane N`), o que el panel se cierre (`pane N closed; send a message to go on`). Si editaste la línea antes (cualquier otra tecla, Ctrl+U, un pegado o la rueda), el panel muestra `typed command changed: send a message to go on` y nada se reanuda; Ctrl+C olvida la línea en silencio. Una línea escrita antes de tu último mensaje muestra `typed command is from an earlier turn; send a message to go on`, y un Enter que no se puede seguir (el panel aún ejecuta otro comando) muestra `could not follow the command: send a message to go on`. Cerrar un panel o una pestaña, o salir, mientras el chat espera un comando pregunta antes (`Close pane? a command the chat waits for is running (y/n)`, `Close tab? ...`, `Quit? ...`). Necesita que la carpeta del panel sea legible y nunca se aplica a una ejecución del orquestador.

**Aplicación automática de escrituras.** En modo `run`, pulsar `a` en lugar de `y` en la revisión de un lote que propuso tu propio chat lo aprueba como `y` (la misma puerta: todas las líneas vistas y el retardo de 800 ms) y, cuando ese lote se ha aplicado entero, activa la aplicación automática para esa conversación: los siguientes lotes del panel se aplican sin revisión, y el chat dice `applied without review: <path> (<kind> +<a> -<r>), ...`, con las primeras 10 rutas y después `+N more`. Mientras está activa, el panel lleva una insignia roja ` RUN+A `. Vive solo en memoria y termina, diciendo por qué (`Auto-apply is off because ...`), con una conversación nueva o reanudada, un cambio de modo, un cambio de carpeta, desactivar las herramientas, cerrar el panel o salir, y cuando un lote no se aplica. Las plantillas de entorno (`.env.example`...), los archivos de compilación, los diffs gruesos y los lotes demasiado grandes para revisar abren siempre la revisión, incluso con la aplicación automática activa. En los tres primeros se ofrece `a`: aprueba ese lote y sigue activando la aplicación automática para los siguientes lotes simples, y esos lotes seguirán abriendo la revisión; un lote demasiado grande para revisar no se puede aprobar. Una conversación que leyó texto de GitHub, los lotes de trabajadores, una ejecución de orquestación y las carpetas de unidad siempre piden la revisión, y `a` no se ofrece ahí. Enter aprueba la revisión de un lote como `y`, pero nunca activa la aplicación automática. `/applied` escrito en el compositor (un comando tuyo: no crea ningún mensaje y nada llega al modelo) lista los lotes aplicados sin revisión en esta conversación, del más reciente al más antiguo, cada uno con su línea del chat. `Enter` abre el documento completo en solo lectura (las flechas y `PageUp`/`PageDown` lo desplazan; `y`, `a` y `Enter` solo muestran un aviso y no escriben nada) y `Esc` vuelve atrás y luego cierra. La línea del chat nombra 10 rutas (las filas de la lista muestran esa misma línea); el documento que abres con `Enter` muestra todas las rutas. Si no hay ninguno, dice `no batch was applied without review in this conversation`. Guarda los últimos 50 lotes: cuando se descarta el primero, el chat dice `only the last 50 batches applied without review are kept for /applied`. La lista vive solo en memoria y desaparece con la conversación, el panel o al salir; nada se guarda en el historial. Con texto después (`/applied now`) avisa `/applied takes no arguments` y conserva el texto; para enviar un mensaje que sea `/applied`, escribe `//applied`. Un patrón de `review_always` (ver arriba) mantiene su lote en revisión.

![a aprueba el primer lote y activa la aplicación automática; los siguientes lotes se aplican sin revisión y /applied los lista](docs/assets/run-auto-apply.gif)

La confirmación de `Ctrl+Space`, `e` (un bloque de la respuesta, no una llamada del modelo) solo escribe, en todos los modos.

**Corre solo.** `cd`, `pwd`, `ls`, `tree`, `find`, `grep` y `rg`, cuando todas sus rutas, y el directorio del panel si no se da ninguna, quedan dentro de la carpeta del chat. `pwd` corre en cualquier sitio y un `cd` sin ruta va a `~`. `tree`, `grep` y `rg` además solo actúan dentro de `$HOME`.

Con un motor en la nube, `cat`, `head`, `tail` y `wc` también corren solos (de uno a cuatro archivos; `head` y `tail` aceptan `-n N` o `-N`, nunca `-f`), y también `git`, `rg`, `fd`, `bat`, `jq`, `docker`, `make`, `tmux` y `curl` con exactamente `--version`; sus archivos siguen las mismas reglas de rutas, y una ruta secreta pregunta. Un motor local pregunta por ellos (`not run alone on a local engine`) y tu `y` los ejecuta.

Con un motor en la nube, tres comandos de `git` también corren solos: `git status` (`-s`, `-b`, hasta 4 rutas), `git --no-pager log -n N` (`--oneline`, `--stat`, hasta 4 rutas) y `git --no-pager diff` con `--stat`, `--name-only` o `--name-status` (y `--cached` o `--staged`, hasta 4 rutas). Solo listan: un `git diff` a secas, `git show` y `git log -p` pueden imprimir el contenido de secretos versionados, así que preguntan, igual que `git log` sin `-n`, un `git` sin `--no-pager` (un paginador esperaría teclas) y cualquier opción global (`-c`, `-C`, `--git-dir`, `--work-tree`). Git puede ejecutar un programa por la configuración propia del repositorio (`core.fsmonitor`, `diff.external`, un `include.path`, un filtro o un controlador textconv), así que antes de ejecutarlo lazarobox lista las claves de `.git/config` con el entorno limpio y solo lo deja pasar cuando todas están en una lista corta de claves inertes (`core.{repositoryformatversion,filemode,bare,logallrefupdates,ignorecase,precomposeunicode,symlinks}`, el `url`, `fetch` y `pushurl` de un remoto, el `remote`, `merge` y `rebase` de una rama, `user.name`, `user.email`, `extensions.objectformat`). Un repositorio con submódulos (un gitlink en el índice o un `.gitmodules` en su raíz) también pregunta, porque git lanza un git hijo en cada uno que lee la configuración propia del submódulo. Cualquier otra clave, o una configuración que no se puede listar, pregunta con `the git config here may run a program`, y eso no cuenta para la pausa. Tu configuración global de git es tuya y no se juzga. `git status` y `git diff --stat` listan todo el repositorio, no solo la carpeta del chat (solo nombres y recuentos, sin contenido). Huecos conocidos: un repositorio con directorio git separado (`--separate-git-dir`) o desnudo, y las variables `GIT_*` definidas en el shell del propio panel no están cubiertos.

El comando tiene que ser uno solo: sin `&&`, `;`, `|`, `$`, `*`, comillas invertidas ni redirecciones, solo con las opciones que lista la gramática de abajo, como máximo 8 palabras simples y con sus rutas dentro de la carpeta del chat. Cualquier otro pregunta, y `gh` siempre pregunta, sean cuales sean sus argumentos; `git` también pregunta salvo los comandos de arriba y `git --version`. `ask` tampoco ejecuta ninguno de estos por su cuenta: cada comando pregunta.

**Pregunta.** La confirmación dice el motivo:

- Cualquier otro comando, `git` (más allá de los tres de arriba) y `mkdir` incluidos, o uno que la gramática de abajo no admite.
- Un comando `git` en un repositorio cuya configuración puede ejecutar un programa, o cuya configuración no se puede listar (`the git config here may run a program`).
- Una ruta, o el directorio del panel, fuera de la carpeta del chat (`the command reaches outside the chat's folder`).
- Un archivo para `cat`, `head`, `tail`, `wc`, `grep` o `rg` que no es un archivo normal, como una FIFO, un dispositivo o un socket (`a path in the command is not a regular file`); una carpeta pregunta con los verbos de lectura y está bien para `grep -r` y `rg`, que también rechazan una FIFO, un dispositivo o un socket que haya dentro de esa carpeta (`rg` no recorre los ocultos ni los ignorados). Se comprueba justo antes de ejecutar, como las demás comprobaciones de rutas.
- Con un motor en la nube, todo comando cuando la carpeta del chat es `$HOME`, `/` o una carpeta que contiene `$HOME`, también a través de un enlace simbólico (`the chat's folder is your home or /`). Con un motor local esta regla no se aplica.
- Un `grep -r` sobre una carpeta con más de 5000 entradas, o un `rg` que leería más de 5000 (`the folder is too large to check`). Para `rg` la comprobación recorre la carpeta con el mismo recorrido de ripgrep: salta los ocultos y lo que ignoran `.gitignore`, `.ignore`, `.rgignore`, `.git/info/exclude`, las exclusiones globales de git y los archivos de ignorados de las carpetas superiores, y respeta `--max-depth`; así un `target/` o un `node_modules/` ignorado no cuenta para ese límite. Aun así, lo que hay en las carpetas ignoradas (sin entrar en las ocultas) se juzga igual, por si el `rg` instalado entra en ellas. Con `-t` o `-T` también juzga los archivos ocultos, porque un tipo puede incluirlos (`rg -t sh` lee `.bashrc`).
- Un `rg` cuando las exclusiones globales de git, o un `.ignore`, `.rgignore`, `.gitignore` o `.git/info/exclude` de una carpeta de debajo, ignorada o no, o de una superior, tienen una línea `!`, que podría hacerle leer archivos ocultos: el `rg` instalado puede aplicar esos archivos de otra forma que la comprobación (`an ignore file may let the search read hidden files`).
- Un `rg` cuyo recorrido encuentra una carpeta o un archivo de ignorados que no se puede leer, o más de 100 000 entradas contando las ignoradas (`a folder in the search cannot be checked`).

**Nunca corre solo.** Pregunta con `a path in the command is not allowed to run directly`:

- Una ruta sensible (ver «Rutas que rechazan las herramientas de lectura»), también si se llega a ella por un enlace simbólico.
- Un `find`, `grep -r` o `rg` sobre una carpeta que contiene una carpeta de secretos (`~/.ssh`, `~/.gnupg`, credenciales…).
- Un `grep -r` o un `rg` que leería un archivo sensible por su nombre o su posición (`.env`, `.git/config`, `.git/FETCH_HEAD`…), y un `grep`, `rg`, `cat`, `head`, `tail` o `wc` al que se le da uno de esos archivos, un `.git/config` o un `.git/FETCH_HEAD` (lista las URL de los remotos, que pueden llevar un token).

**Gramática.** Un único comando de hasta 8 palabras separadas por un solo espacio:

- `cd` (como mucho una ruta), `pwd` (ninguna), `ls` (flags `l a h t r 1`, hasta 4 rutas), `tree` (`-d`, `-L <n>`, una ruta; sin `-a`, para no listar nombres de archivos ocultos).
- `grep` (flags `i n l c w v F E H h s o x r`, `-A`/`-B`/`-C`/`-m <n>`, un patrón y al menos una ruta; sin `-R` ni `-f`).
- `rg` (flags `i s S n N l c w v F x H o`, `-A`/`-B`/`-C`/`-m <n>`, `-t`/`-T <tipo>`, `--max-depth <n>` y algunas opciones largas (`--ignore-case`, `--count`, `--no-heading`…); sin `--hidden`, `--no-ignore`, `-u`, `-L`, `--pre` ni `-z`).
- `find` (`-name`, `-iname`, `-type f|d|l`, `-maxdepth`, `-mindepth`; sin `-exec`, `-delete`, `-fprint`, `-ok` ni `-L`).
- Gramática extendida, solo con un motor en la nube (uno local pregunta): `cat` (`-n`), `head` y `tail` (`-n N` o `-N` de hasta 4 dígitos, nunca `-f`) y `wc` (`-l`, `-w`, `-c`), cada uno con uno a cuatro archivos y ninguno desde stdin; y `--version` solo, sin nada más, para `git`, `rg`, `fd`, `bat`, `jq`, `docker`, `make`, `tmux` y `curl`.
- `git`, solo con un motor en la nube: `status` (opciones `s b`, `--short`, `--branch`), `--no-pager log` (`-n <n>` obligatorio, `--oneline`, `--stat`) y `--no-pager diff` (obligatoria una de `--stat`, `--name-only`, `--name-status`, más `--cached`, `--staged`), cada uno con hasta 4 rutas; entre `git` y el subcomando solo cabe `--no-pager`.
- Las palabras solo admiten letras latinas (también acentuadas), dígitos y `. _ / @ % + : , = ~ -`; el espacio solo va dentro de comillas. Cualquier otra cosa pregunta, por ejemplo cirílico, CJK, emoji, `*` o `;`.
- Las rutas y los patrones pueden ir sin comillas o entre comillas simples o dobles (`ls -la "Mis Documentos"`): una palabra entera entre comillas, sin `$`, comilla invertida, `\`, `!` ni otras comillas. El verbo nunca va entre comillas.
- No entran `&&`, `;`, `|`, `$`, redirecciones, globs ni otras opciones largas. Las rutas pasan la misma política que las herramientas de lectura, comprobada sobre el directorio real del panel.

**Panel libre y pausa.** El panel debe estar sin comando en ejecución, sin línea a medias, sin el foco, en la pestaña visible y con el locale en UTF-8; si no, se usa la confirmación normal. Cada turno admite como máximo 5 comandos automáticos, y tres rechazos seguidos pausan el modo `run` hasta el final del turno. Solo cuentan los de gramática y los de ruta no permitida (`a path in the command is not allowed to run directly`); salir de la carpeta, una carpeta amplia, demasiado grande o que no se puede comprobar, un archivo de ignorados con una línea `!` y el estado del panel (ocupado, foco, línea a medias…) no cuentan. El contador vuelve a cero cuando un comando se ejecuta y en cada turno nuevo.

**Lecturas y búsquedas.** En `run`, `grep` (que solo busca dentro de la carpeta del chat) y `read_file` de un archivo dentro de la carpeta del chat corren sin confirmación, también con motores en la nube, y su resultado va al modelo. La ruta se juzga sobre la ruta real: un enlace simbólico dentro de la carpeta que apunta fuera cuenta como fuera, y la propia lectura vuelve a juzgarla sobre el archivo que abre, sin seguir enlaces, así que un enlace cambiado en el último momento no saca la lectura de la carpeta. Si la carpeta del chat es `$HOME` o `/` (o una carpeta que contiene `$HOME`), nada se lee solo: con un motor en la nube cada lectura y cada `grep` piden confirmación, y con uno local las lecturas siguen como en `ask`. Leer un archivo fuera de la carpeta del chat pide confirmación con cualquier motor, también con uno local; si esa ruta no se puede mostrar tal cual se abriría (demasiado larga, con caracteres invisibles o de control), se deniega con `path cannot be shown safely`, porque ninguna confirmación podría aprobarla. Las rutas sensibles (ver «Rutas que rechazan las herramientas de lectura») se siguen rechazando como siempre, sin preguntar y sin leerse. Una lectura que corre sola no cuenta como tu `y`: un `edit_file` posterior del mismo archivo sigue pidiendo confirmación. `edit_file`, `run_command`, las escrituras y las herramientas de usuario no cambian, y en `ask` las lecturas y búsquedas siguen como antes.

**Por qué pide confirmación.** La confirmación de un comando que no corrió directamente muestra una línea con el motivo y el trozo que lo causó, por ejemplo ``shell metacharacter: `&&` ``, ``` `mkdir` is not on the run list ```, ``` `git diff --stat .` is not a listed git command ``` o `a command is still running in the pane`. Los caracteres de control, de formato (bidi, espacio de ancho cero) e invisibles se dibujan como `?`. La línea solo aparece si la confirmación tiene una fila libre; el comando completo siempre se muestra.

**Salida que ve el modelo.** El modelo recibe el texto que quedó en pantalla tras el comando, no un flujo de la shell:

- Máximo 8 KiB y 200 filas: se conservan el principio y el final y se marca el recorte. Pasa por la misma limpieza y redacción de secretos que las herramientas de lectura.
- Un `cd` informa además del directorio nuevo. Un comando que sigue corriendo a los 30 s devuelve `still running` con lo visible hasta entonces, y el chat sigue mientras el comando continúa en el panel (`Ctrl+C` en el panel lo detiene). Cuando ese comando termina, el chat se reanuda otra vez solo con su salida final, empezando por `lazarobox: the command you approved in pane N finished.`; si el chat sigue respondiendo o tiene un borrador cuando el comando termina, la salida espera a que el chat esté libre y la caja de mensaje vacía; nunca se escribe sobre un borrador. `Ctrl+C` en el panel, `Esc` o `Ctrl+C` en el chat, un mensaje nuevo o cerrar el panel terminan ese seguimiento, o descartan la salida que retiene, con una línea en el chat (`pane N: you interrupted the command; send a message to go on`, `stopped waiting for the command in pane N`, `pane N closed; send a message to go on`). El resultado nunca incluye el código de salida.
- Si la shell reescribe lo escrito (por ejemplo las abreviaturas de **fish**), no se reconoce el eco del comando y el resultado es `output not available`.
- Si tu prompt ocupa varias líneas, las superiores pueden colarse en la salida que recibe el modelo (se redactan, pero no se detectan).
- Un programa a pantalla completa, que escribas en la shell mientras corre el comando, o un panel que se cierra, tampoco devuelven salida.
- **Un comando que pide una entrada** (una contraseña de `sudo`, una pregunta `[Y/n]`) muestra `pane N: waiting for your input in the pane; type it there (it is never sent to the chat)`. La espera empieza cuando el eco del terminal está apagado (la señal propia del kernel para una contraseña), el programa está delante y el panel lleva 1 s en silencio; el reloj de 30 s se pausa mientras tanto. Escribe la respuesta en el panel: el chat continúa solo cuando termina el comando. Lo que escribes en el panel nunca llega al modelo: las filas donde escribiste se sustituyen por `[input typed in the pane: hidden]`, y si escribiste con el cursor oculto se retiene toda la salida (`output not available: you typed in the pane`). Una contraseña escrita con el eco apagado nunca está en pantalla. Si nadie escribe en 5 min, el chat sigue con `pane N: no input after 5 min; the chat goes on (the command still waits in the pane)`.

**Privacidad.** En `run` la salida del panel **se envía al modelo**, también con motores en la nube (claude, codex, gemini): puede incluir nombres de archivos, rutas y lo que imprima el comando. También se envían, sin preguntar, el texto de los archivos de la carpeta del chat que el modelo lea y las líneas que encuentre con `grep`. En `ask` el modelo no recibe nada de la salida ni del directorio. Si algo no debe salir de tu máquina, no uses `run` con esa conversación.

Riesgos residuales (diseño D20/D21 de `auto-execute`):

- Hooks de `cd` (`chpwd`, direnv, un prompt que ejecuta `git status`) corren en tu shell al cambiar de directorio. `CDPATH` y `cdable_vars` pueden mandar `cd nombre` a otro sitio.
- Entre la comprobación de la ruta y la escritura hay una ventana en la que un enlace simbólico puede cambiarse (TOCTOU). Se comprueba de nuevo justo antes de escribir, pero no se elimina.
- Continuación del prompt (PS2): si dejaste abierta una comilla, un `$(`, un heredoc o un bucle, o una línea que acaba en `\`, `&&`, `|`, `do` o `then`, el comando del modelo puede unirse a lo tuyo. Las palabras entre comillas son texto inerte y lazarobox rechaza texto con comillas sin cerrar, pero el caso en que lo cierras tú no se detecta hasta tener marcas de prompt (OSC 133).
- Una línea de prompt que se cuele en la salida, como se dijo arriba.
- `ls`, `tree` y `find` exponen solo nombres y los metadatos de `ls -l` (incluidos los destinos de enlaces simbólicos), nunca el contenido de los archivos; `grep` y `rg` envían al modelo las líneas que encuentran. Con un motor local y la carpeta del chat en `$HOME` o `/`, esto vale para toda esa carpeta. Los montajes bind no se detectan.
- El locale se lee del entorno de lazarobox; un archivo rc que lo cambie después no se ve.
- Una línea que dejaste a medias, `read`/`select` y los programas que reaccionan sin Enter pueden seguir mezclándose con el comando del modelo.

### Motores CLI: claude, codex y gemini

El chat puede hablar con los CLIs **claude**, **codex** y **gemini** que ya tengas instalados y con la sesión iniciada (`claude`, `codex login`, `gemini`). lazarobox no pide ni guarda claves de API: arranca el CLI, le pasa la conversación por la entrada estándar y lee su respuesta. Se eligen como cualquier otro motor, en el menú de IA o en `[ai.tasks.chat]`.

Versiones comprobadas: claude 2.1.299, codex-cli 0.142.5 y gemini 0.63.0. Otras versiones pueden fallar (ver «Si un CLI cambia»). Las herramientas con codex necesitan codex 0.125 o posterior.

**claude necesita la versión 2.1.259 o posterior**, porque las opciones de solo texto que usa lazarobox (`--permission-prompts none` entre ellas) no existen en versiones anteriores. Con una versión menor, lazarobox no lanza claude: el menú marca la fila con `update needed: 2.1.259+` y el chat muestra cómo actualizar (`claude update`, `brew upgrade claude-code` o `npm i -g @anthropic-ai/claude-code@latest`); después, `Ctrl+Espacio` `m` y `r` vuelven a detectar la versión. Si no se puede leer la versión, claude se lanza igualmente. Nunca se quitan opciones de solo texto para que quepa un claude antiguo.

**Solo texto.** El chat es de texto: el CLI se lanza con opciones fijas que le quitan las herramientas, de modo que no ejecuta comandos, no edita archivos ni usa servidores MCP. Pedirle «crea un archivo» no crea nada. Es la primera capa; la segunda es la jaula.

**La jaula (Landlock en Linux, Seatbelt en macOS).** Cada turno de un CLI se ejecuta dentro de una jaula del núcleo (Landlock, ABI 3 o superior; lazarobox se relanza a sí mismo para aplicarla antes de arrancar el CLI). La jaula **bloquea**:

- la lectura de todo lo que no se haya concedido: tu `$HOME`, `~/.ssh`, `~/.gnupg`, las carpetas de otros CLIs (`codex` no puede leer `~/.claude`) y `/tmp`;
- la escritura fuera de la carpeta de estado del propio CLI (`~/.claude` y `~/.claude.json`, `$CODEX_HOME` o `~/.codex`, `~/.gemini`) y de un directorio temporal privado de cada turno;
- la ejecución de programas: solo se puede ejecutar el intérprete (node) y el propio CLI. `ssh`, `curl`, `bash` o `git` no se pueden lanzar directamente;
- abrir puertos TCP para escuchar (desde Landlock ABI 4).

El directorio de trabajo del CLI es una carpeta vacía y privada, el entorno se limpia (`SSH_AUTH_SOCK`, `GPG_AGENT_INFO`, agentes y variables de otras sesiones) y no se usa ninguna shell.

**Disponibilidad por sistema:**

- **codex y gemini** exigen la jaula. Sin ella (otro sistema operativo, un núcleo sin Landlock o una instalación que la jaula rechaza) no se lanza ningún proceso y el panel indica `<motor>: not available on this system yet: <motivo>`. Una instalación que la jaula rechaza no se detecta en el panel: se ve al enviar, como el error `the CLI did not start: its jail could not be enforced: <motivo>`, y en la lista de motores del menú como `refused · <motivo>` (la fila no se puede elegir; `y` copia el motivo completo, que nombra la instalación y qué hacer).
- **claude** funciona también sin la jaula: en ese caso el panel avisa una vez con `claude runs without the jail here: <motivo>`. En ese modo solo lo protegen las opciones de solo texto.
- En sistemas que no son Linux ni macOS no hay jaula. El chat funciona con claude (sin la jaula, protegido solo por sus opciones de solo texto) y con Ollama, mientras que codex y gemini no arrancan. El mensaje lo indica: `the CLI jail needs Linux or macOS; on this system use claude or Ollama for chat`.
- **macOS: codex y gemini corren dentro de la jaula (Seatbelt).** Se aplica con `/usr/bin/sandbox-exec`, con el mismo reparto de permisos que en Linux (ver abajo). macOS 14 o posterior es la versión admitida; una versión anterior no se bloquea si la comprobación inicial pasa, pero no está probada. Al arrancar, lazarobox comprueba con tres programas de prueba (uno permitido, una escritura denegada y una ejecución denegada) que la jaula de verdad restringe, con un único límite total de 10 s. Si falla, codex y gemini se rechazan, nunca se ejecutan sin jaula.
- **macOS no está soportado oficialmente.** Lo que sigue describe cómo está implementado, no una garantía. gemini en macOS no se ha verificado en un Mac real: se prueba en CI con CLIs de mentira, no con el gemini real. Quien quiera probar codex en un Mac puede seguir `docs/macos-tester-checklist.md`, pensada para voluntarios; sus resultados no cambian por sí solos el estado de soporte.
- **claude nunca corre dentro de la jaula en macOS.** Guarda su sesión en el llavero (Keychain) y la jaula se lo impediría; en macOS siempre corre sin jaula, solo con sus opciones de solo texto, aunque la comprobación de la jaula falle. El panel lo avisa con `claude runs without the jail here: claude keeps its macOS Keychain login, so it never runs jailed on macOS` y nunca lo trata como «jaula no disponible».

**La jaula en macOS: lo que cambia.**

- Las lecturas de sistema (`/usr/lib`, `/System/Library`, `/private/etc`, los prefijos de Homebrew…) se conceden en solo lectura, porque dyld las necesita. El `$HOME` sigue cerrado salvo la carpeta de estado del propio CLI y la carpeta temporal privada del turno.
- **Lista de carpetas del `$HOME` que nunca se conceden** (además de `~/.ssh`, `~/.gnupg` y las carpetas de otros CLIs): todo `~/Library`, es decir, la propia carpeta y todo lo que hay dentro (`Keychains`, `Application Support`, `Caches`, `Preferences`, `Cookies`, `Mail`, `Messages`, `Safari`, `Containers`, `Group Containers`, `Mobile Documents`, `Accounts`, `Calendars`, los datos de Chrome o de 1Password, `Developer`...). La única excepción es una lista corta de lugares de instalación: hoy solo `~/Library/Application Support/fnm` (las versiones de node de fnm). Se juzga la ruta tal como se pide y ya resuelta, y las carpetas de credenciales siguen rechazadas aunque cayeran bajo una excepción.
- **Qué abre la jaula para TLS:** la búsqueda mach de `com.apple.SecurityServer` (el demonio de confianza y llavero). codex la necesita para verificar los certificados TLS a través de Security.framework; sin ella no llega a `api.openai.com`. Es una búsqueda mach hacia `securityd`, que lee los llaveros fuera de la jaula y puede servir ELEMENTOS del llavero por ese puerto, con sus propias ACL y avisos; los ficheros del llavero (`~/Library/Keychains`) siguen denegados por el perfil, pero el acceso por el servicio no. Es un riesgo aceptado.
- Una disposición donde un programa ejecutable cae dentro de una carpeta escribible (o al revés) se rechaza, porque Seatbelt suma las reglas y el CLI podría ejecutar lo que escribe.
- Un CLI de scripts con `#!/usr/bin/env node` recibe además el permiso de ejecutar `/usr/bin/env`, y un `node` de Homebrew puede leer su `openssl.cnf`.

**Riesgos aceptados en macOS:** (1) el servicio `com.apple.SecurityServer` descrito arriba. (2) La red de la jaula de macOS está abierta hacia fuera, así que un CLI enjaulado puede alcanzar `localhost` (loopback), tu red local (LAN) y la dirección de metadatos de la nube (169.254.169.254), igual que cualquier otro destino. Es lo que necesita para hablar con su proveedor; abrir puertos para escuchar sí está bloqueado.

**Riesgos que quedan (léelos):**

- **La jaula limita, no es un sello.** Landlock no controla `mmap` con permiso de ejecución, así que el cargador dinámico que necesita un CLI de scripts podría arrancar un programa legible; por eso se retiran de la lectura `/usr/bin`, `/usr/sbin` y `/bin`. Los programas que quedan bajo `/usr/lib` siguen siendo alcanzables. Las restricciones de `execve` son defensa en profundidad. La red **no** está restringida: un CLI puede conectar a cualquier destino (es lo que necesita para hablar con su proveedor).
- **codex y gemini no cargan automáticamente tus instrucciones, _skills_ ni _system prompt_** (la carpeta de estado de cada turno es privada), pero eso no es un aislamiento total: una herramienta que ejecute el modelo dentro de la jaula sigue pudiendo leer y escribir `~/.gemini` y `~/.codex`, porque la jaula los concede para poder renovar el inicio de sesión. Tampoco se buscan archivos `AGENTS.md` ni `GEMINI.md` en carpetas superiores: codex se lanza con `project_root_markers=[]` y gemini con `context.memoryBoundaryMarkers = []`, de modo que solo se mira la carpeta de trabajo (vacía y privada).
- **Las carpetas de estado son escribibles.** El CLI debe poder renovar su sesión, así que `~/.claude`, `$CODEX_HOME`/`~/.codex` y `~/.gemini` están en modo escritura. Si un modelo consiguiera que el CLI escribiera ahí una configuración (por ejemplo, hooks o servidores MCP), una ejecución posterior de ese CLI **sin** la jaula (tú, en tu terminal) la ejecutaría con tus permisos.
- **claude reescribe `~/.claude.json` en el sitio.** Dentro de la jaula no puede crear el archivo temporal junto a `~/.claude.json`, y escribe directamente sobre él. Un corte en mitad de la escritura, o dos claude a la vez, pueden dejarlo dañado. Se está estudiando `CLAUDE_CONFIG_DIR` para evitarlo.
- **El _system prompt_ de claude se ve en `ps`.** claude recibe el prompt del perfil como argumento de línea de comandos, visible para cualquier proceso local mientras dura el turno. codex y gemini lo reciben por la entrada estándar y en `ps` solo se ven opciones fijas y el nombre del modelo.
- **La respuesta es la palabra del modelo.** Los modelos pueden negarse o inventar una justificación («no tengo permisos»). La garantía real está en la ausencia de herramientas y en la jaula, no en lo que diga el modelo.
- **Comprobación pendiente:** la línea base de llamadas al sistema con `strace` (M12/M14) no se ha tomado porque `strace` no estaba instalado. En su lugar se midió qué programas arranca cada turno (solo node y el CLI nativo) y que el turno funciona con la jaula completa.

**claude.** Usa `--tools ""`, sin servidores MCP, sin comandos con barra y sin guardar sesión (`--no-session-persistence`). El prompt del perfil sustituye al prompt integrado del CLI.

**claude: lista de modelos.** La lista sale del propio claude: al detectar los motores, lazarobox ejecuta una vez `claude -p /model --output-format json` (el comando `/model`, que no hace ningún turno del modelo ni cuesta nada) con las opciones de solo texto del chat (`--tools ""`, `--strict-mcp-config`, `--safe-mode`, `--permission-prompts none`, `--no-session-persistence`), con un límite de 5 s, sin entrada estándar, con el entorno depurado y en la carpeta privada de lazarobox, dentro de la jaula de claude. A diferencia del chat, que sin jaula sigue con solo sus opciones, la lista **nunca** se pide sin jaula; en macOS, donde claude no se enjaula, no se pide. De la respuesta se leen los alias de la línea `Available: sonnet, opus, …, default, or a full model ID.` y el selector muestra `default (CLI picks)`, después cada alias tal cual en el orden de claude (`sonnet`, `opus`, `haiku`, `fable`, `best`, `sonnet[1m]`, …) y al final `custom…`. Se guarda en memoria y se renueva igual que la de codex (10 minutos; `r` en el menú la vuelve a pedir). Si no hay jaula, el comando falla, tarda más de 5 s o responde algo que no se entiende, se muestra la lista fija de siempre (`Opus 5.5`, `Sonnet 5.5`, `Haiku 5.5`, `Fable 5.1`) con la nota `model list unavailable: <motivo>`. Un modelo guardado que no esté en la lista de claude (por ejemplo un identificador completo) se conserva y se marca `not in your account's list`.

**Herramientas con claude (Tools with claude).** **Activas** desde que el usuario pasó la comprobación manual el 2026-10-17: claude figura en `MCP_VERIFIED` (la lista de motores cuya comprobación manual pasó). Con `[ai.tools] enabled` activo, cada turno hace esto.

Comprobado con un claude 2.1.302 real y un servidor MCP de prueba: `--tools ""` no oculta las herramientas MCP, `--allowedTools=mcp__lazarobox` las permite y el `tool_use` llega como `assistant.message.content[]` con `name` `mcp__lazarobox__<herramienta>`. El usuario comprobó a mano el efecto de `MCP_TOOL_TIMEOUT` y la llamada completa dentro de lazarobox el 2026-10-17.

- lazarobox abre un socket Unix privado por chat (carpeta 0700, socket 0600) y escribe en la carpeta temporal privada del turno un `mcp.json` (0600) que lanza `lazarobox __mcp-serve <socket>` como servidor MCP `lazarobox`. El token de la sesión va **solo** en la sección `env` de ese archivo, nunca en los argumentos (`ps` los muestra) ni en el entorno de claude; la carpeta se borra al acabar el turno.
- claude recibe `--mcp-config=<mcp.json>` y `--allowedTools=mcp__lazarobox` (con `=`: ambas opciones aceptan varios valores y, sin él, se tragarían lo que venga detrás), mantiene `--tools ""` y `--strict-mcp-config` (ningún otro servidor, ninguna herramienta propia) y `MCP_TOOL_TIMEOUT=900000` (15 min, para que esperar tu `y` no corte la llamada).
- Un turno con herramientas cambia además `--safe-mode` por `--setting-sources=` (vacío): `--safe-mode` desactiva también los servidores MCP, así que con él claude no vería las herramientas. Con `--setting-sources=` no se leen tus ajustes de usuario, de proyecto ni locales, ni habilidades, _hooks_ o comandos, y se carga solo nuestro servidor; los ajustes gestionados o de empresa (_managed_) podrían seguir aplicándose. Los turnos de solo texto, y el reintento sin herramientas, mantienen `--safe-mode`.
- El _prompt_ de sistema cambia **solo en un turno que de verdad corre con las herramientas conectadas**: en vez de decir que no tienes acceso a nada, cuenta que hay herramientas (buscar un directorio, listar, leer un archivo y escribir un comando en el panel de shell, que apruebas con `y`) y que sigue sin poder cambiar archivos. Si el turno cae a solo texto (sin jaula, sin _shim_, jaula que rechaza la disposición), el _prompt_ es el de siempre. Lo mismo vale para codex y gemini.
- La jaula concede lo mínimo para el _shim_: ejecutar el binario de lazarobox (su ruta canónica, no `/proc/self/exe`, que dentro del CLI es node), su cargador ELF solo si el del CLI no lo cubre, y leer y escribir **el archivo** del socket. No se concede ninguna carpeta, y `ssh`, `curl` o `~/.ssh` siguen bloqueados. El binario y su cargador pasan antes la misma comprobación de confianza que un intérprete (ni el archivo ni su carpeta escribibles por grupo u otros, y fuera de `/tmp`); si no la pasan, el turno sigue como texto.
- Solo cuenta lo que ejecuta lazarobox: con herramientas, el decodificador de claude acepta solo bloques `text`, `thinking`, `redacted_thinking` y `tool_use` llamados `mcp__lazarobox__*` (las filas del chat las pone lazarobox, no se leen de la salida del CLI); cualquier otro tipo de bloque termina el turno con `claude tried to use a tool`. En un chat de solo texto rechaza además cualquier bloque cuyo tipo contenga `tool` o acabe en `_use` (y toda herramienta, también las nuestras, porque no se ofreció ninguna), y tolera tipos de bloque nuevos e inocuos.
- Si algo del cableado falla (no se puede resolver el binario, escribir el archivo, o la jaula rechaza esa disposición), o claude corre sin jaula, **el turno sigue como solo texto** y el chat lo avisa en cada turno que cae a texto: `tools are off for this turn: they could not be set up`. Ese turno cierra también su socket y su token en el acto. La jaula nunca se ensancha para que las herramientas quepan. Una excepción: el turno del **coordinador** (el de un chat con ORCH) no sigue como texto, porque sin sus herramientas no puede orquestar. La ejecución termina antes de llamar al modelo con un error visible, `the coordinator cannot get its tools: <causa>; <consejo>`. Si la causa es un binario o carpeta escribible por el grupo u otros, el consejo es `run lazarobox from a folder not writable by group or others, or assign another engine to orchestrate` y la causa trae el `chmod` que lo arregla; en cualquier otra causa (jaula no sondeada o ausente, disposición demasiado amplia, cableado que falla) es `assign another engine to orchestrate`, con la pista de la propia causa si la tiene. Los chats con herramientas y los workers siguen como texto con el aviso.

**Herramientas con codex (Tools with codex).** **Activas** desde que el usuario pasó la comprobación manual el 2026-10-17: codex figura en `MCP_VERIFIED` (la lista de motores cuya comprobación manual pasó). Con `[ai.tools] enabled` activo, cada turno hace esto.

Comprobado a mano por el usuario con un codex real el 2026-10-17 (2g.6 y 2g.7): los `-c mcp_servers.*` bajo `--ignore-user-config`, las claves `env_vars`, `tool_timeout_sec` y `startup_timeout_sec`, la aprobación de una llamada MCP en `exec` y el elemento `mcp_tool_call`. La clave `default_tools_approval_mode = "approve"` se comprobó con codex 0.162.1 (necesita codex 0.125 o posterior).

- codex recibe el servidor por argumentos `-c mcp_servers.lazarobox.*` (valores TOML): `command` (el binario de lazarobox), `args = ["__mcp-serve", "<socket>"]`, `env_vars = ["LAZAROBOX_MCP_TOKEN"]`, `tool_timeout_sec = 900` (15 min, para que esperar tu `y` no corte la llamada), `startup_timeout_sec = 20` y `default_tools_approval_mode = "approve"` (codex corre con la política de aprobación `never` y nuestras herramientas no llevan anotaciones MCP: sin esto codex rechazaría él mismo cada llamada y ninguna llegaría a tu aprobación; la aprobación sigue siendo la de lazarobox, solo de este servidor; clave comprobada con codex 0.162.1, presente desde codex ~0.125: con una versión anterior codex la rechaza y el turno falla con su error de configuración). No se escribe ningún archivo de configuración.
- El token de la sesión va **solo** en el entorno del propio proceso de codex (`env_vars` solo nombra la variable y codex la pasa al _shim_); nunca en los argumentos (`ps` los muestra), nunca en la salida de depuración de lazarobox y, si el CLI lo repite por stderr, se sustituye por `(..)` antes de mostrar el motivo del fallo. Los argumentos solo llevan rutas, que no son secretos.
- Se mantienen `--ignore-user-config`, el sandbox de solo lectura y las funciones desactivadas (shell y parches siguen apagados). La jaula concede lo mismo que con claude: ejecutar el binario de lazarobox, su cargador si hace falta y leer y escribir **el archivo** del socket, tras la misma comprobación de confianza.
- Solo cuenta lo que ejecuta lazarobox: con herramientas, el decodificador de codex acepta además de `agent_message`, `reasoning`, `error` y `todo_list` un `mcp_tool_call` cuyo `server` sea exactamente `lazarobox`; otro servidor, uno ausente o cualquier otro tipo de elemento termina el turno con `codex tried to use a tool`. En un chat de solo texto no se acepta ninguna herramienta, tampoco la nuestra (el decodificador de codex sigue siendo una lista de tipos permitidos también ahí, a diferencia del de claude).
- Si algo del cableado falla, o codex corre sin jaula, **el turno sigue como solo texto** y el chat lo avisa: `tools are off for this turn: they could not be set up`; ese turno cierra su socket y su token en el acto. El turno del coordinador termina con el error visible descrito arriba, en vez de seguir como texto.

**Herramientas con gemini (Tools with gemini).** **Activas** desde que el usuario pasó la comprobación manual el 2026-10-17: gemini figura en `MCP_VERIFIED` (la lista de motores cuya comprobación manual pasó). Con `[ai.tools] enabled` activo, cada turno hace esto.

Comprobado a mano por el usuario con un gemini real el 2026-10-17 (2h.6 y 2h.7): que gemini lee los ajustes del espacio de trabajo con `--skip-trust` en la carpeta del turno, que la política de administrador gana a la regla que lo deniega todo, el significado de `trust` y `timeout`, y el nombre que gemini da a la herramienta (`mcp_lazarobox_<herramienta>`).

- gemini corre en `<carpeta del turno>/work`, no en la carpeta vacía compartida. Ahí se escribe `.gemini/settings.json` con `mcpServers.lazarobox` (`command`, `args = ["__mcp-serve", "<socket>"]`, `env`, `timeout = 900000` —15 min, para que esperar tu `y` no corte la llamada— y `trust = true`, porque quien te pregunta es lazarobox). Archivo 0600 en carpetas 0700, y todo se borra al terminar el turno.
- gemini solo lee los ajustes del espacio de trabajo si la carpeta es de confianza, y `--skip-trust` llega tarde: por eso un turno con herramientas arranca gemini con `GEMINI_CLI_TRUST_WORKSPACE=true` en el entorno (solo en esos turnos). Tus propios servidores de `~/.gemini/settings.json` ya no se cargan (el `GEMINI_CLI_HOME` privado no los contiene); `--allowed-mcp-server-names=lazarobox` sigue siendo la segunda barrera. Con la carpeta de confianza, el `trust = true` del servidor sí se aplica y gemini no pide su propia confirmación para las herramientas de lazarobox (es lo previsto: pregunta lazarobox). Confiar también habilita más cosas (variables de un `.env` hacia arriba, `GEMINI.md` de carpetas superiores, hooks y skills del proyecto): los ajustes generados las apagan con `advanced.ignoreLocalEnv`, `context.memoryBoundaryMarkers = []`, `hooksConfig.enabled = false` y `skills.enabled = false` (gemini 0.63.0). No hay ajuste para un `.gemini/.env` de una carpeta superior, que gemini lee siempre en una carpeta de confianza; las políticas del espacio de trabajo están desactivadas en el propio gemini 0.63.0. La regla de la política lleva `toolName = "*"` además de `mcpName`: sin él, gemini descarta el archivo por inválido.
- Se añaden `--allowed-mcp-server-names=lazarobox` y `--admin-policy=<archivo>` en la forma con `=`, porque ambas opciones aceptan varios valores y un valor suelto se tragaría lo que viniera después. La política (`mcpName = "lazarobox"`, `allow`) va en el nivel de administrador, que según la tabla de niveles de gemini está por encima de la regla de usuario que lo deniega todo (prioridad 999, que dentro de un mismo archivo no se puede superar). Se mantienen `-e none` y esa regla: cualquier otra herramienta sigue denegada. Un turno con herramientas usa `--approval-mode default` en lugar de `plan`, porque `plan` hace que gemini le diga al modelo que solo puede escribir archivos `.md` de plan y entonces se negaba a preparar archivos; un turno solo de texto mantiene `plan`. Sin interfaz, `default` nunca pregunta: lo que la regla deniega sigue denegado. Fuera de `plan`, gemini ya no cambia en silencio a otro modelo ante un error de cuota o capacidad en una ejecución sin interfaz, así que un 429 en un turno con herramientas falla en lugar de cambiar de modelo, lo que encaja con que lazarobox nunca elige el motor ni el modelo por ti.
- El token de la sesión va **solo** en el `env` de ese `settings.json`; nunca en los argumentos (`ps` los muestra), nunca en la salida de depuración de lazarobox y, si el CLI lo repite por stderr, se sustituye por `(..)` antes de mostrar el motivo del fallo. La jaula concede lo mismo que con claude y codex: ejecutar el binario de lazarobox, su cargador si hace falta y leer y escribir **el archivo** del socket, tras la misma comprobación de confianza.
- Solo cuenta lo que ejecuta lazarobox: con herramientas, el decodificador de gemini acepta un `tool_use` solo si su `tool_name` es `mcp_lazarobox_<herramienta>`. Así la `read_file` propia de gemini (sin prefijo) no se confunde con la nuestra; cualquier otra herramienta, o un nombre ausente o que no sea texto, termina el turno con `gemini tried to use a tool`. En un chat de solo texto no se acepta ninguna, tampoco la nuestra.
- Si algo del cableado falla (no se puede escribir el archivo, la jaula rechaza esa disposición, el binario no es de confianza), o gemini corre sin jaula, **el turno sigue como solo texto**, en la carpeta vacía de siempre y con los argumentos de siempre, y el chat lo avisa: `tools are off for this turn: they could not be set up`; ese turno cierra su socket y su token en el acto y borra el `work`. El turno del coordinador termina con el error visible descrito arriba, en vez de seguir como texto.

**codex.** La lista de modelos sale de **tu cuenta**: al detectar los motores, lazarobox ejecuta una vez `codex debug models` (con un límite de 4 s, sin entrada estándar, con el entorno depurado y en la carpeta privada de lazarobox), dentro de la misma jaula que usa el chat de codex, de modo que solo puede escribir en la carpeta de estado de codex (`$CODEX_HOME` o `~/.codex`). Igual que al usar codex, ese comando puede actualizar el catálogo desde OpenAI con tu sesión y renovar la caché de codex (`models_cache.json`). Sin la jaula no se ejecuta y solo aparece `default`. El resultado se guarda en memoria y se renueva como máximo cada 10 minutos (al arrancar y al abrir el menú se reutiliza); la tecla `r` del menú lo vuelve a pedir siempre. Si una renovación falla, se conserva la lista anterior mientras tenga menos de 10 minutos. El selector muestra `default (CLI picks)` y, a continuación, los modelos que tu cuenta lista, con su nombre visible; lo que se guarda en `config.toml` es siempre el identificador (por ejemplo `gpt-6.1-sol`). Con un codex antiguo, sin ese subcomando, o si el comando falla, solo aparece `default`. Un modelo asignado o escrito en `custom…` que no esté en la lista de tu cuenta se marca `not in your account's list`; es solo un aviso y no bloquea la elección, porque la lista puede estar desactualizada. Elige un modelo que **tu cuenta admita**. Con una cuenta de ChatGPT, solo algunos modelos funcionan: el modelo por defecto de codex (por ejemplo `gpt-5.5`) puede fallar con `The '<modelo>' model is not supported when using Codex with a ChatGPT account`. Pon el nombre en `[ai.tasks.chat] model = "..."` o en la fila `custom…` del selector. codex usa `$CODEX_HOME` si está definido. Se lanza sin guardar sesión (`--ephemeral`), con el sandbox de solo lectura y con todas sus herramientas desactivadas.

**codex: instrucciones y _skills_ propios.** `--ignore-user-config` solo omite `config.toml`, y codex no ofrece ninguna opción para dejar de cargar `~/.codex/AGENTS.md` (se comprobó que `project_doc_max_bytes=0` no lo evita). Por eso cada turno ejecuta codex con un `CODEX_HOME` privado, dentro de la carpeta temporal del turno, que solo contiene un enlace simbólico a tu `auth.json` (no se copia ni se mueve). Así no llegan al proveedor ni tu `AGENTS.md` ni tus _skills_ ni tu `config.toml`. Cuando codex renueva su inicio de sesión escribe en `auth.json` en el sitio, así que la renovación sigue el enlace y llega a tu archivo real.

**gemini.** Notas:

- Elige un modelo que tu cuenta tenga disponible; el modelo automático puede responder «high demand» (503), y algunos modelos agotan la cuota diaria o ya no se ofrecen a cuentas nuevas. Un error del proveedor aparece en el panel con su texto.
- gemini **guarda sus propias sesiones**, pero las nuevas van a la carpeta privada del turno (`GEMINI_CLI_HOME`), que se borra al terminar. Los archivos de sesión antiguos siguen en `~/.gemini/tmp/cli-cwd/chats/` (`session-*.jsonl`): quedan **fuera de `chat.db`**, no se borran al borrar una conversación ni por retención y no tienen los permisos `0600` de `chat.db`. Elimínalos tú si lo necesitas.
- gemini ya no lee tu `GEMINI.md`, tus _skills_ ni tus ajustes: cada turno arranca con un `GEMINI_CLI_HOME` privado (dentro de la carpeta temporal del turno, que se borra al terminar) que solo contiene enlaces simbólicos a tus archivos de inicio de sesión (`oauth_creds.json`, `google_accounts.json`, `gemini-credentials.json`, si existen) y un `settings.json` con el tipo de autenticación que elegiste y `context.memoryBoundaryMarkers` vacío, para que no busque `GEMINI.md` en las carpetas superiores. No se copia ningún secreto. Si un turno no puede preparar esa carpeta, falla con el aviso `cannot prepare the private home of the CLI` en lugar de usar la tuya. lazarobox también descarta `GEMINI_SYSTEM_MD` del entorno del hijo. Tu `~/.gemini/.env` **no se enlaza**, porque gemini aplica todas sus claves y volvería a cargar variables como `GEMINI_SYSTEM_MD`: se abre sin seguir enlaces (debe ser un archivo regular tuyo de 64 KiB como máximo; si no, se omite con un aviso) y se escribe un `.env` privado (`0600`) solo con `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_GENAI_USE_VERTEXAI`, `GOOGLE_GENAI_USE_GCA`, `GOOGLE_CLOUD_PROJECT`, `GOOGLE_CLOUD_LOCATION` y `GOOGLE_APPLICATION_CREDENTIALS`. El mismo archivo (vacío si no tienes ninguno) está en la carpeta de trabajo de gemini para que su búsqueda de `.env` hacia arriba no llegue a tu carpeta personal. Si defines `GEMINI_CLI_HOME`, de ahí se toman los enlaces, pero solo si es absoluta y canónica, una carpeta tuya que otros no puedan escribir, no es `/` ni un lugar demasiado amplio (`~/.ssh`, `~/.claude`…) y contiene un `.gemini` real tuyo; si no, el turno se rechaza con un aviso, igual que en la jaula. Los avisos de inicio de sesión se muestran una vez por ejecución. Si no hay ningún archivo de inicio de sesión ni `GEMINI_API_KEY`/`GOOGLE_*`, o no se puede leer el tipo de autenticación de `settings.json` (se aceptan comentarios `//` y `/* */`), el chat lo avisa antes del turno; con codex, `codex has no login at ~/.codex/auth.json; run codex login`. También se descartan `GEMINI_SYSTEM_MD`, `GEMINI_CLI_SYSTEM_SETTINGS_PATH`, `GEMINI_CLI_SYSTEM_DEFAULTS_PATH` y `GEMINI_CLI_TRUSTED_FOLDERS_PATH`; las variables de clave de API (`GEMINI_API_KEY`, `GOOGLE_*`, `OPENAI_API_KEY`) se pasan a propósito, porque son la forma de iniciar sesión.
- **Renovación del inicio de sesión de gemini.** Si gemini renueva `oauth_creds.json` durante un turno (crea un archivo nuevo y lo renombra sobre el enlace), la renovación **no se guarda de vuelta**: lazarobox nunca escribe tus archivos de credenciales. Cada turno renueva el token otra vez, lo que es algo más lento, y si Google rotara el _refresh token_ tendrías que iniciar sesión de nuevo con `gemini`.
- codex y gemini ya no conservan estado entre turnos (caché de modelos, identificador de instalación): cada turno arranca desde cero, lo que cuesta alguna llamada extra.
- Con gemini, el modo `plan` **no** basta como barrera (el modelo puede salir de él). El chat desactiva las herramientas con una política que deniega todas (un archivo temporal que lazarobox escribe en la carpeta privada del turno), sin extensiones y sin servidores MCP.
- Si tu `node` es el de Homebrew (sus bibliotecas viven bajo `.linuxbrew/Cellar` y `opt`), la jaula concede en solo lectura exactamente las carpetas de bibliotecas que el propio ejecutable declara y los archivos `openssl.cnf` y `cert.pem` de Homebrew; nunca el prefijo completo. Esta regla vale para cualquier CLI cuyo ejecutable (el intérprete de un script o el binario nativo) declare un RUNPATH o RPATH en su ELF, no solo para `node`.

**Si un CLI cambia.** Las listas de herramientas desactivadas son fijas y los decodificadores aceptan solo los tipos de evento que conocen:

- codex **falla cerrado**: si una versión nueva añade un tipo de elemento o retira una opción que lazarobox desactiva (`Unknown feature flag`), el chat muestra un error hasta que se actualice lazarobox. gemini hace lo mismo con los tipos de evento desconocidos.
- Un `node` ubicado en una carpeta con permiso de escritura para el grupo (por ejemplo con `umask 002`), o bajo `/tmp`, se **rechaza** para los CLIs de scripts dentro de la jaula: se prueba primero el `node` instalado junto al CLI y luego los del `PATH`, y si ninguno es de confianza el CLI no arranca (si es obligatorio, el panel dice que no está disponible).

#### Solución de problemas de los mensajes de los CLIs de IA

Cada mensaje de abajo explica por qué no se puede usar un CLI. Ninguno cambia lo que permite la jaula: solo informan de qué regla dijo que no.

| Mensaje | Qué significa y qué hacer |
| --- | --- |
| `<cli>: not available on this system yet: Landlock ABI 3+ needed (Linux 6.2); this kernel has ABI 2` | codex y gemini necesitan la jaula y el núcleo es demasiado antiguo. Actualiza a Linux 6.2 o posterior. |
| `<cli>: not available on this system yet: Landlock is unavailable or blocked (kernel, container or seccomp)` | El núcleo no tiene Landlock, o algo (un entorno de ejecución de contenedores, un filtro seccomp, la lista de LSM) lo bloquea. |
| `<cli>: not available on this system yet: the CLI jail needs Linux or macOS; on this system use claude or Ollama for chat` | Este sistema operativo no tiene jaula, así que codex y gemini no se ejecutan en él. Usa claude (corre sin la jaula, solo con sus opciones de solo texto) u Ollama. |
| `<cli>: not available on this system yet: the macOS jail is unavailable: <reason>; on this system use claude or Ollama for chat` | macOS: falló la comprobación inicial de la jaula (`/usr/bin/sandbox-exec is missing`, `sandbox-exec refused a test program`, `the sandbox did not block a test action`, `the sandbox check timed out`, ...). No se arrancó nada y el mensaje que escribiste se queda en el compositor. Usa claude u Ollama. |
| `the macOS sandbox could not be applied` | macOS: `sandbox-exec` salió con 71 en un turno, así que la jaula no estaba aplicada. Se informa como un error de la jaula, no del CLI, y el CLI nunca corre sin la jaula. |
| `the CLI did not start: its jail could not be enforced: <reason>` | La jaula rechazó esta instalación o el programa auxiliar no pudo aplicarla. El motivo es una de las filas siguientes o la propia línea del programa auxiliar. No se arrancó nada. |
| `tools are off: <dir> and <binary> are writable by its group (install with umask 022 to keep it); run: chmod g-w <dir> <binary>` (también `... by others; run: chmod o-w ...` y `... by its group or others; run: chmod go-w ...`) | El programa que sirve las herramientas (el propio lazarobox) o su carpeta puede ser sustituido por otra persona, así que un chat normal o un worker corre como texto y el aviso nombra cada ruta que hay que arreglar; un turno del coordinador termina en cambio con `the coordinator cannot get its tools: ` seguido del mismo texto. Con `umask 002` (Ubuntu, Debian, Parrot), `cargo install` deja `~/.cargo/bin` y el binario en 775 (con escritura para el grupo): ejecuta el comando una vez, por ejemplo `chmod g-w ~/.cargo/bin ~/.cargo/bin/lazarobox-shell`. Cuando la escritura de grupo es la única causa, el aviso lleva `(install with umask 022 to keep it)` antes del comando, de modo que el comando queda el último para pegarlo: instala con `(umask 022; cargo install lazarobox-shell --locked)` (un subshell: no cambia el umask de tu shell) y no volverá a salir, aunque una carpeta que ya esté en 775 necesita `chmod g-w ~/.cargo/bin` una vez, porque el umask solo afecta a los archivos nuevos; la actualización desde la aplicación ya ejecuta `cargo install` con umask 022; `lazarobox-shell --check-install` imprime el mismo diagnóstico (sale con 0 si es de confianza y con 1 si no). Si la ruta no es tuya, su propietario debe arreglarla (sudo). La regla no se relaja para un grupo privado. |
| `tools are off: cannot check <path>: permission denied` | No se pudo inspeccionar la ruta (permisos o un error de E/S), así que no es de confianza. Arregla el acceso a ella y a sus carpetas. |
| `... <path> is writable by its group or others, so <node> is not trusted; run: chmod go-w <path>` | El `node` que ejecuta un CLI basado en scripts (o su carpeta) puede ser sustituido por otros usuarios, así que no es de confianza. Ejecuta el comando, que nombra la ruta real que falló. Si la carpeta no es tuya (por ejemplo `/usr/local/bin`), el mensaje dice en su lugar que su propietario debe arreglarla (sudo). |
| `... <path> is under a scratch folder; install the interpreter elsewhere` | El intérprete está bajo `/tmp` o `/var/tmp`. Instala `node` fuera de ellas. |
| `... no node found to run the CLI script; install it next to the CLI or on PATH` | El CLI es un script y no se encontró ningún intérprete de confianza. |
| `... <path> (from the script's #! line) does not exist; reinstall the CLI` | El script nombra una ruta fija de intérprete que ya no existe (una versión de node eliminada). Reinstalar el CLI la reescribe. |
| `... <path> is too broad for the jail; keep the CLI and its state in folders of their own` | El CLI, su cargador o su carpeta de estado (`$CODEX_HOME`, `~/.codex`, ...) es un lugar amplio como `/usr/local` o `$HOME`. Instala el CLI en su propia carpeta. |
| `... cannot read <path>`, `... the program loader <path> is not a regular file`, `... $HOME is not set or not an absolute path`, `... $HOME (<path>) does not exist` | No se pudo resolver el archivo del CLI, su cargador o `$HOME`. Comprueba que existen. |
| `refused · <short reason>` | En la lista de motores del menú, para codex y gemini, que nunca corren sin la jaula. La fila no se puede elegir. El motivo es el mismo texto corto de abajo, por ejemplo `…/bin is run and written`. Pulsa `y` para copiar el motivo completo, que nombra cómo está instalado codex (`standalone`, `npm`, `homebrew`) y qué hacer. |
| `available · no jail: <short reason>` | En la lista de motores del menú, solo para claude (la versión cede su sitio al motivo cuando la fila es estrecha). El CLI está instalado pero aquí no correría enjaulado (`Landlock ABI 2, needs 3+`, `Linux/macOS only · use claude` (codex y gemini; claude muestra `needs Linux or macOS`), `jail unavailable · use claude` (macOS), `<folder> too broad`, `interpreter not trusted`, `no node`, ...). El chat muestra la frase completa, y codex y gemini no arrancarán. Pulsa `y` en la fila para copiar el motivo completo. |
| `the CLI did not start: its jail could not be enforced` (sin motivo) | El programa auxiliar de la jaula falló por un motivo fuera del conjunto fijo que informa, así que no se muestra ninguno. Actualiza lazarobox y vuelve a intentarlo; si persiste, infórmalo. |
| `available · version unknown` | Se encontró el CLI, pero `<cli> --version` falló, agotó el tiempo o no imprimió nada legible. Puede que aún funcione; prueba a ejecutarlo en una terminal. |
| `model list unavailable: codex exited <n>: <last stderr line>` | En el selector de modelos. `codex debug models` falló (un codex antiguo sin el subcomando, sin sesión iniciada, ...). Ejecuta `codex login` o actualiza codex y pulsa `r` en el menú. Mientras tanto solo se ofrecen `default` y `custom...`. La nota se reparte en hasta cuatro filas; sobre ella, Enter o `y` copia el motivo completo. |
| `model list unavailable: timed out after 4 s` / `output over 2 MiB` | El listado fue demasiado lento o demasiado grande y se descartó. Pulsa `r` para intentarlo de nuevo. |
| `model list unavailable: unexpected output format` / `the list is empty` | codex respondió, pero no con un catálogo de modelos (un codex más nuevo o más antiguo), o sin ningún modelo listado. Para claude: su respuesta a `/model` no tenía línea `Available:`, era un error o no nombraba ningún alias; mientras tanto se muestra la lista fija de claude. |
| `model list unavailable: claude exited <n>: <last stderr line>` / `timed out after 5 s` | En el selector de modelos. `claude -p /model` falló o fue demasiado lento. Mientras tanto se ofrece la lista fija de claude (`Opus 5.5`, ...); pulsa `r` en el menú para intentarlo de nuevo. |
| `model list unavailable: jail: <reason>` | El listado corre en la misma jaula que el chat, así que valen las filas de la jaula de arriba. |
| `claude runs without the jail here: <reason>` | claude puede correr solo con sus opciones de solo texto; el motivo es cualquiera de las filas de arriba. |
| `<cli> does not know the option <flag>: this <cli> is older than lazarobox needs; update it ... and try again` / `this <cli> is older than lazarobox needs: it rejected an option; ...` | El CLI instalado es demasiado antiguo para conocer una opción que pasa lazarobox. La opción solo se nombra cuando es una que pasa el propio lazarobox, también cuando el CLI la informa con su valor (`--model=<name>` nombra `--model`, nunca el valor); cualquier otra palabra no se repite. Actualiza el CLI de la forma en que se instaló (`claude update`, `npm i -g @anthropic-ai/claude-code`, `brew upgrade`, ...). lazarobox nunca quita la opción: es parte de lo que mantiene al CLI en solo texto. |
| `claude <version> is too old for lazarobox (it needs 2.1.259 or newer); update it: claude update, brew upgrade claude-code, or npm i -g @anthropic-ai/claude-code@latest; then refresh from the menu (Ctrl+Space m, then r)` | El claude detectado es anterior a `--permission-prompts none` (2.1.259), así que su turno se rechaza antes de arrancar nada. Actualiza claude. En la lista de motores del menú la fila dice `available · update needed: 2.1.259+`. Una versión ilegible nunca bloquea. |

### Herramientas de búsqueda y escritura (`[ai.tools]`)

Además de leer, un modelo puede buscar en el proyecto y proponer cambios. Cada familia tiene su interruptor en `[ai.tools]`, **todos desactivados por defecto salvo `issue_draft`**, y solo actúa si `enabled = true` y el motor del chat tiene las herramientas verificadas:

```toml
[ai.tools]
enabled = true
search = true      # glob, grep y la lectura por ventanas de read_file
write = false      # create_dir, write_file, edit_file, propose_batch
exec = false       # run_command: comandos de la cadena de herramientas (ver más abajo)
git = false        # git_status, git_diff, git_log (solo lectura)
git_write = false  # git_add, git_commit, git_identity_set y git_commit_reauthor (escriben; cada una pide tu `y`)
github = false     # gh_issue_list, gh_issue_view y gh_pr_view (solo lectura; ver GitHub)
issue_draft = true # gh_issue_draft: abre el formulario de Feedback con un borrador (ver Borrador de issue)
```

La pestaña **Tools** del menú muestra las filas **Search**, **Write**, **Exec**, **Git**, **Git write**, **GitHub** e **Issue draft** (`h`/`l` para cambiar, `s` para guardar); **Write**, **Exec** y **Git write** llevan una línea de aviso (`Can change files or run code`); **GitHub** lleva la suya (`Reads issues and PRs; locks auto-run in that chat`), porque solo lee, y con el modo solo local activo (en el borrador del menú) lee `off: local only`, no cambia con `h`/`l` y el pie dice `GitHub tools are off while local only is on`; **Approval** lleva `ask: y runs; run: safe reads alone, rest y; per chat` (`ask`: cada comando espera tu `y`, que lo ejecuta; `run` también pulsa Enter en los comandos de solo lectura `cd`, `pwd`, `ls`, `tree`, `find`, `grep` y `rg` y, con un motor en la nube, también `cat`, `head`, `tail`, `wc`, `<programa> --version` y tres lecturas de `git` (ver la [lista del modo `run`](#modo-run)), y todo lo demás pregunta; una conversación que leyó texto de GitHub nunca se ejecuta sola; el modo vale por chat). Guardar solo escribe esas claves y conserva el resto de `config.toml`. Con todos los interruptores desactivados, las herramientas son las de siempre. Ollama admite 24 rondas de herramientas por turno cuando alguna de estas familias está activa (8 en caso contrario).

#### Búsqueda: `glob` y `grep`

Con `search = true` el modelo recibe dos herramientas, que trabajan dentro de la carpeta de origen del chat:

- `glob` (`pattern`, y opcionalmente `path`) lista los ficheros cuya ruta relativa casa con un patrón (`*`, `?`, `**`, `[a-z]`). Devuelve solo nombres, ordenados y con un máximo de 100. Nunca pregunta, como `list_dir`.
- `grep` (`pattern`, y opcionalmente `path`) busca una expresión regular en el texto de los ficheros, con un motor de tiempo lineal (sin _look-around_ ni referencias hacia atrás; el patrón admite hasta 512 bytes). Devuelve `ruta:línea:texto`, con un máximo de 100 coincidencias o 20 KiB, y 200 caracteres por línea; el resultado dice cuándo se ha recortado. Con un motor en la nube (claude, codex, gemini) **pide tu `y` en cada llamada**, en cualquier modo de aprobación (`search <patrón> in <carpeta>`); con un motor local se ejecuta sin preguntar.
- Ambas se saltan los enlaces simbólicos, `.git`, `node_modules`, `target`, `dist`, `build`, `.venv` y `__pycache__`, y los ficheros binarios, no UTF-8 o de más de 1 MiB (en `grep`). Los nombres que parecen secretos se omiten y el resultado lo dice; `grep` compara contra el texto ya censurado, así que un patrón no puede servir para sondear un secreto.
- `read_file` admite `start_line` y `max_lines` para leer una ventana de un fichero largo, e indica dónde empieza la siguiente.
- Si hay un lote pendiente de revisar, las tres herramientas ven también los cambios en espera, marcados con `(pending, not on disk)`. El texto de un fichero no puede imitar esa marca.

#### Escritura: lotes con revisión

Con `write = true` el modelo recibe cuatro herramientas. **Ninguna toca el disco** hasta que apruebas el lote:

| Herramienta                    | Qué hace                                                                                       |
| :----------------------------- | :--------------------------------------------------------------------------------------------- |
| `create_dir` (`path`)          | Prepara una carpeta nueva.                                                                     |
| `write_file` (`path`, `content`) | Prepara un fichero entero (hasta 32 KiB): nuevo, o uno existente pequeño que se sustituye.   |
| `edit_file` (`path`, `old`, `new`) | Prepara el cambio de un texto que aparece exactamente una vez (`old` y `new`, hasta 16 KiB cada uno). Edita la versión preparada si la hay. |
| `propose_batch`                | Cierra el lote y abre la revisión. Rechaza un lote vacío o de más de 50 entradas o 1 MiB (pide dividirlo). |

El modelo puede preparar cambios a lo largo de varios turnos antes de proponer. Mientras un lote espera tu respuesta no admite más cambios. Un `write_file` sobre un fichero existente solo se acepta si mide hasta 64 KiB y su texto no cambia al censurar secretos; si no, el modelo debe usar `edit_file`.

**La revisión.** Un lote propuesto abre una vista a panel completo dentro del chat: un fichero nuevo muestra su texto, una edición o sustitución muestra su diff y una carpeta nueva muestra su ruta. Un cambio en un fichero de construcción (`Makefile`, `build.rs`, `Cargo.toml`, `package.json`, `*.sh`, flujos de `.github/workflows`, etc.) lleva un aviso visible. La cabecera muestra cuántas líneas has visto y cuántas faltan.

| Tecla                 | Acción                                                                                              |
| :-------------------- | :-------------------------------------------------------------------------------------------------- |
| `y`                   | Aprueba **todo** el lote. Solo actúa cuando has visto en pantalla todas las líneas (puerta de cobertura) y han pasado 800 ms desde el primer dibujo (armado). Antes, la cabecera dice `↓ to unlock y` o `y in 0.4s`; si pulsas `y` con líneas sin ver, durante 2 s indica cuántas faltan y que debes desplazarte. |
| `n` / `Esc`           | Rechaza **todo** el lote: no se escribe nada y el modelo recibe `denied`. También esperan los 800 ms de armado, salvo que el lote no se pueda revisar (demasiado grande), donde `n` actúa de inmediato. |
| `a`                   | En modo `run`, en un lote que propuso tu propio chat: aprueba como `y` (misma puerta y mismo armado) y, cuando ese lote se ha aplicado entero, activa la aplicación automática de la conversación. |
| `Enter`               | Aprueba como `y`, solo en revisiones de lote (de chat, de trabajador o huérfano); nunca activa la aplicación automática. Una tecla mantenida nunca aprueba. |
| `Ctrl+C`              | Deniega la llamada (`cancelled`) y cancela el turno. El lote se queda como huérfano (ver abajo).    |
| `↑` `↓` / `j` `k`, `PgUp` `PgDn`, `Home` `End`, rueda | Desplazan la revisión. Saltar con `Home`/`End` no cuenta las líneas que se saltan; solo cuenta lo que se dibuja. |

Es todo o nada: no se aprueba un fichero suelto. Una línea que solo está en un panel oculto, en otra pestaña o fuera de pantalla no cuenta como vista. Si ya hay otra aprobación pendiente, `propose_batch` devuelve `denied` (`another approval is pending`).

**Revisión al terminar el turno.** Si el turno termina con normalidad y el modelo dejó cambios preparados sin llamar a `propose_batch` (algo frecuente en modelos locales pequeños), la revisión del lote se abre sola, con las mismas reglas que un lote propuesto: cobertura, 800 ms, `y` lo aplica y `n` o `Esc` lo descarta. No se abre sola si ya hay otra aprobación pendiente en el chat.

**Huérfanos.** Si cancelas el turno, falla o el CLI agota su tiempo con un lote preparado o propuesto, el lote **se conserva** en el chat (también si la cancelación llega justo al proponer, antes de que veas la petición). El panel muestra una insignia arriba a la izquierda: ` staged 3 ` mientras el turno sigue vivo y el lote aún no se ha propuesto, y ` orphan 2 · Ctrl+G ` cuando el turno ya no existe (se estrecha a ` O2 ` si falta sitio). Con `Ctrl+G` se abre la revisión del huérfano, con las mismas reglas (cobertura, 800 ms): `y` lo aplica, `n` o `Esc` lo descarta y `Ctrl+C` solo cierra la vista. Un huérfano nunca se aplica mientras un turno de ese panel siga en curso. Al modelo se le avisa, en su siguiente turno, de que aplicaste o descartaste el lote (con cifras, sin rutas).

Cerrar el panel del chat y salir de lazarobox **descartan** los lotes pendientes, con un aviso (`discarded N staged entries`). Nada se guarda: tras reiniciar no queda ningún lote.

#### Modelo de amenazas de la escritura

- **Nada toca el disco antes de `y`.** Preparar, buscar y proponer no crean, cambian ni borran nada; solo el paso de aplicar de un lote aprobado escribe.
- **La raíz de escritura es la carpeta de origen del chat, siempre dentro de `$HOME`.** Se rechaza si el origen falta, es `$HOME`, un ancestro de `$HOME`, una carpeta del sistema o queda fuera de `$HOME`, y cualquier ruta que, tras resolver `..` y enlaces, salga de la raíz. También se rechaza todo lo que esté en `.git/` o `node_modules/` y los nombres de secretos (`.env`, `.npmrc`, `~/.ssh`...). Todos los rechazos devuelven el mismo texto, con la carpeta del chat para que el modelo sepa desde dónde cuentan sus rutas: `path not available (paths are relative to the chat's folder ~/proyecto)`. Así no revelan si una ruta existe. La única excepción llega después de que la política aceptó la ruta: si falta la carpeta padre, el texto la nombra (`path not available: the folder src/ does not exist (paths are relative to the chat's folder ~/proyecto)`), lo mismo que `list_dir` ya le mostraría. Las lecturas de `.git/config` y `.git/FETCH_HEAD` también se rechazan.
- **Una plantilla de entorno (`.env.example`, `.env.sample`, `.env.template`, `.env.dist`) es la única excepción a los nombres de secretos, y siempre pregunta.** `write_file` y `edit_file` pueden prepararla, pero solo llega al disco con tu `y` en la revisión del lote, en cualquier modo de aprobación. Además, `edit_file` sobre una plantilla, y `write_file` sobre una plantilla que ya existe, preguntan antes como una lectura, también en motores locales, porque su respuesta revela qué contiene; si lo deniegas, la respuesta es la misma sea cual sea el contenido. Un worker de orquesta no puede preguntar, así que recibe el rechazo habitual al sobrescribir una plantilla existente. Crear una plantilla nueva no pregunta antes de la revisión del lote. `.env` y `.env.local` siguen rechazados, y leer la plantilla también.
- **Reglas de contenido: se rechaza, nunca se limpia.** El texto nuevo no puede tener UTF-8 inválido, caracteres de control, de dirección (_bidi_) o de ancho cero, ni finales de línea CRLF. `edit_file` rechaza un fichero que no sea UTF-8 o tenga CRLF o NUL. Límites: 32 KiB por `write_file`, 16 KiB por campo de `edit_file`, 1 MiB por fichero editado, 50 entradas y 1 MiB por lote.
- **En motores en la nube, `edit_file` pregunta como `read_file`, una vez por fichero y turno.** Las respuestas de `old`/`diff` (existe, no existe, aparece varias veces) revelan qué contiene un fichero, así que el aviso es el mismo que el de `read_file`; si lo deniegas no se prepara nada. Un `read_file` permitido antes del mismo fichero también cubre la edición; un turno nuevo vuelve a preguntar. Un motor local nunca pregunta.
- **El modelo no ve el diff ni la base de la edición.** Las filas del diff y el texto base solo se dibujan para ti; el modelo recibe cifras y rutas (`staged <ruta> (batch: N of 50 entries ...)`, `applied N paths`), nunca contenido del disco. Cuando el lote se aplica, el resultado acaba con `Continue with any step the user asked for that is not finished yet.`, porque los modelos pequeños tienden a pararse tras la revisión. Si el modelo intenta `run_command`, `git_add` o `git_commit` con cambios preparados sin proponer, el rechazo le dice `propose them first with propose_batch, then call this tool again`.
- **Comprobación previa, diario y deshacer.** Al aprobar, lazarobox vuelve a abrir cada destino sin seguir enlaces (`openat2` con `RESOLVE_BENEATH` y `NO_SYMLINKS` en Linux; un recorrido con `O_NOFOLLOW` en macOS) y compara su contenido con la copia de cuando se preparó. Si algo cambió (_drift_), se rechaza **todo** el lote y no se escribe nada. Después escribe cada fichero con un temporal en la misma carpeta y un renombrado atómico (sin escribir a través de enlaces simbólicos ni de ficheros con enlaces duros), y anota cada paso en un diario. Si un paso falla, deshace los anteriores en orden inverso. Si el deshacer también falla, el resultado es `partial` y lista exactamente las rutas que quedaron cambiadas, para que las revises a mano.
- **Huérfanos y descarte.** Un lote cancelado o con tiempo agotado se conserva como huérfano y solo se aplica si lo revisas con `Ctrl+G`; uno que el modelo dejó sin proponer al terminar su turno con normalidad abre su revisión sola, con la misma puerta (cobertura y 800 ms); no se aplica nunca con un turno del mismo panel en curso. Cerrar el panel y salir descartan el lote.
- **Una salida por señal descarta en silencio.** Con `SIGTERM` o `SIGHUP` no se muestra el aviso de descarte, porque el lote vive solo en memoria y no se escribe nada de todas formas.
- **Linux y macOS.** En macOS no hay `openat2`: cada carpeta se abre componente a componente con `O_NOFOLLOW` y se comprueba su ruta real con `F_GETPATH`, y un create usa `renameatx_np` con `RENAME_EXCL` (que no pisa un nombre ocupado). Un denegado del sistema (`EPERM` o `EACCES`, por ejemplo TCC) se trata como un rechazo.
- **macOS: sistemas de ficheros sin renombrado atómico.** Solo APFS y HFS+ admiten `RENAME_EXCL`. En exFAT, SMB o NFS el aplicar devuelve `this system or volume does not support a safe no-replace write` y deshace lo ya hecho.
- **macOS: metadatos.** Reemplazar un fichero crea uno nuevo y lo renombra encima, así que se pierden sus atributos extendidos, las ACL, la marca de cuarentena y las etiquetas del Finder (en Linux se pierden los atributos extendidos). Además, el fichero nuevo toma el grupo de la carpeta que lo contiene (semántica BSD).
- Otras plataformas: el aplicar devuelve `this system or volume does not support a safe no-replace write` y deshace lo ya hecho.

#### Ejecución: `run_command`

Con `exec = true` el modelo recibe `run_command`, que ejecuta un comando de la cadena de herramientas del proyecto. No hay shell: el programa y cada argumento van por separado. Solo se admite una lista cerrada de programas y subcomandos:

| Programa                  | Subcomandos admitidos                                                      |
| :------------------------ | :------------------------------------------------------------------------- |
| `cargo`                   | `build`, `check`, `test`, `clippy`, `run`, `doc` y `fmt` (solo con `--check`) |
| `go`                      | `test`, `vet`, `build`, `run`                                              |
| `npm`, `yarn`, `pnpm`     | `test`, `run <script>` (solo un script declarado en `package.json`), `install` y `ci` |
| `pytest`                  | cualquier argumento admitido                                               |
| `python3 -m pytest`       | lo mismo que `pytest`, con un `python3` bajo las rutas del sistema (`/usr`, `/bin`, `/lib`, `/lib64`, `/usr/local`) o una instalación autocontenida (uv, python.org, o una versión de pyenv cuya carpeta `bin` está en el PATH: su biblioteca estándar está en `<instalación>/lib/python3.X`), que recibe permiso de lectura y ejecución sobre su propia carpeta; cualquier otro (Homebrew, los shims de pyenv) se rechaza nombrándolo; un venv se ejecuta como su intérprete base, sin los paquetes del propio venv; `python3` con cualquier otra cosa se rechaza (`python` también) |

Se rechazan las opciones que cambian de dónde se lee la configuración o el destino (`--config`, `--manifest-path`, `--target-dir`, `--fix`, `-g`, `--registry`, `-modfile`, etc.), las rutas absolutas y los `..`. El tiempo por defecto es de 120 s y el máximo, de 600 s.

- **Cada comando pide tu `y`, en cualquier modo de aprobación** (`ask` y `run`). El aviso muestra exactamente qué se ejecuta (los argumentos con caracteres de shell se muestran entre comillas) y una nota con el límite de tiempo, que la red está activa, que un test puede leer el `.env` y enviarlo, que la salida va al modelo (y, con un motor en la nube, también a su proveedor) y qué ficheros del proyecto ejecuta el programa (`build.rs`, scripts de `package.json`, `conftest.py`, `go.mod`...). Para `install` y `ci` de `npm`, `yarn` y `pnpm` avisa además de que se ejecutan los scripts de instalación del proyecto y de sus dependencias, salvo con `--ignore-scripts`. Si el aviso no cabe entero en pantalla, `y` no aprueba: amplía el panel.
- **Se ejecuta dentro de la jaula Landlock, solo en Linux.** En macOS se rechaza. Si el sistema no tiene jaula, la fila **Exec** del menú de IA dice `on · needs Linux sandbox`.
- **Un comando a la vez por chat y dos en total en la aplicación.** Un segundo comando espera o se rechaza con `a command is already running in this chat` o `too many commands are running; try again later`.
- **`npm`, `yarn` y `pnpm` (`test`, `run`, `install` y `ci`) solo desde la carpeta que contiene `package.json`.** Si no, se rechazan, para que un gestor no lea un `package.json` de una carpeta superior que nadie ha mostrado.
- **Ganchos y configuración de git.** Antes y después de cada ejecución, lazarobox compara los ganchos (_hooks_) y la configuración de git. Si el comando los cambió, el resultado lo dice (`git hooks or config changed during the run (not reverted)`) y **no los revierte**. Si no se puede verificar el estado (una carpeta con demasiadas entradas, una configuración que no se entiende, un límite superado), el resultado indica `could not verify git hooks and config after this run` y el modelo debe tratar el proyecto como posiblemente contaminado y avisarte. Lo mismo ocurre con una ejecución cancelada o que falla después de arrancar: el aviso llega en el siguiente comando de ese chat.
- **Las operaciones de git** (`git`, `git_write`) se describen en la sección siguiente.

#### Git: `git_status`, `git_diff`, `git_log`, `git_add` y `git_commit`

Dos interruptores independientes, ambos desactivados por defecto: **Git** (`git = true`) ofrece las tres de lectura y **Git write** (`git_write = true`) ofrece `git_add`, `git_commit`, `git_identity_set` y `git_commit_reauthor`. No existe ninguna otra operación (ni `push`, `pull`, `checkout`, `reset`, `rebase`...) ni una lista libre de argumentos, y un _worker_ del orquestador nunca puede hacer commit. Linux solamente; `git` debe estar en un lugar del sistema.

| Herramienta  | Qué hace                                                                 | ¿Pregunta?                                   |
| :----------- | :----------------------------------------------------------------------- | :------------------------------------------- |
| `git_status` | Estado acotado y ya analizado.                                           | Motor local: no. Nube: no.                   |
| `git_log`    | Hasta 20 entradas por defecto (máximo 50), con formato fijo.             | Motor local: no. Nube: no.                   |
| `git_diff`   | Diff del árbol de trabajo o del índice, acotado.                         | Motor local: no. **Nube: sí**, antes de ejecutar. |
| `git_add`    | Añade al índice las rutas indicadas.                                     | Siempre.                                     |
| `git_commit` | Crea el commit tras la revisión a panel completo.                        | Siempre, en todos los motores.               |
| `git_identity_set` | Fija el autor de los commits del repositorio (`user.name`, `user.email`). | Siempre, en todos los motores.         |
| `git_commit_reauthor` | Reescribe el autor del último commit (HEAD) con esa identidad.  | Siempre, en todos los motores.               |

**Lectura.** Los nombres de secretos (`.env`, `.npmrc`...) se excluyen por _pathspec_, así que un `.env` rastreado y modificado no aparece en el diff ni en el log, y toda la salida se censura y se entrega como dato no fiable. Se rechazan mientras haya un lote de escritura preparado o propuesto, y una ruta rechazada no abre ningún aviso.

**`git_add`.** Una línea de aviso con las rutas y el número de ficheros. Si las rutas no caben enteras en esa línea, o alguna contiene `'`, se rechaza (no hay revisión alternativa). Nunca añade secretos ni nada dentro de `.git/`, ni siquiera con una carpeta o `.`.

**`git_commit`.** Abre una revisión a panel completo, igual en todos los motores, con:

- el mensaje;
- el aviso `signing disabled for this commit` (el commit se crea sin firmar y sin _trailer_);
- los ganchos (_hooks_) que se van a ejecutar, que corren dentro de la jaula;
- todo el diff del índice, con `--text`.

Se rechaza si hay un secreto en el índice o si el diff queda cortado. Como en un lote de escritura, `y` solo aprueba si has visto todo lo que debe caber. Tras `y`, lazarobox vuelve a comprobar el índice byte a byte; si cambió, no hay commit. El commit tiene un límite de 120 s.

Después del commit, lazarobox compara el árbol que se ha confirmado con el que revisaste. Si difieren (un gancho puede cambiar ficheros), **avisa y no deshace nada**, y sugiere `git reset --soft HEAD~1`. Límite conocido: un gancho `commit-msg` que edite el mensaje no se detecta.

**`git_identity_set`.** Escribe `user.name` y `user.email` con `git config --local`, en el `.git/config` del propio repositorio y nunca en tu configuración global, y el siguiente `git_commit` los usa. El aviso muestra el nombre y el correo que va a escribir. Un nombre o correo con un carácter de control, o un correo sin `@` o con espacios, se rechaza antes del aviso. Tras la `y` se ejecuta en la jaula y vuelve a leer el correo (si se escribe el nombre pero no el correo, el error lo dice: no se deshace); el cambio de esas dos líneas no se informa como cambio de configuración, pero cualquier otro cambio en `.git/config` o en los ganchos sí. En un worktree enlazado escribe la configuración compartida del repositorio.

**`git_commit_reauthor`.** Reescribe solo el autor del último commit (HEAD; no admite otra revisión) con la identidad del repositorio, y deja los ficheros y el mensaje igual byte a byte (salvo que un gancho `commit-msg` o `prepare-commit-msg` cambie el mensaje; después solo se comprueban los ficheros): `git commit --amend --reset-author --no-edit`, sin firma y con los ganchos en la jaula. Se rechaza antes del aviso si no hay ningún commit, si hay algo preparado (acabaría en el commit, secretos incluidos), si HEAD ya está en una rama remota (se subió) o si HEAD ya tiene ese autor. El aviso muestra el id corto, el asunto, el autor actual y el nuevo. Si HEAD o la identidad cambian entre el aviso y tu `y`, no se reescribe nada. Si un gancho cambia los ficheros, avisa, no deshace nada y sugiere `git reset --soft HEAD@{1}`.

#### Modelo de amenazas de `run_command` y de git

- **La lista de programas acota el verbo, no lo que hace el programa.** `cargo test`, `npm run <script>`, `pytest` o `go test` ejecutan código del proyecto: un `build.rs`, un script de `package.json`, un `conftest.py`. Lo que ves en el aviso es la orden; lo que corre es todo lo que esa orden arrastra.
- **La red está activa.** Un programa que corre dentro de la jaula puede leer el `.env` del proyecto (la jaula lo permite) y enviarlo fuera. El aviso lo dice cada vez; no hay «permitir siempre».
- **Residuo: sockets UNIX.** Landlock no cubre la conexión a un socket UNIX existente (un agente de claves, un demonio de Docker accesible). Lo que sea alcanzable desde el proceso, lo es también para el comando.
- **Procesos nietos que se desacoplan.** El proceso se vigila como grupo y se mata al terminar el tiempo, pero un nieto que se desacopla (_daemonizing_) en un grupo propio puede sobrevivir al comando.
- **Los ganchos pueden cambiar un commit después de aprobarlo.** Se detecta (comparación del árbol confirmado con el revisado, aviso y `git reset --soft HEAD~1`), pero no se impide.
- **Un modelo con Exec puede escribir `.git/hooks`.** Se detecta con las instantáneas de integridad antes y después de cada ejecución (`git hooks or config changed during the run (not reverted)`), pero no se impide ni se revierte. Revisa siempre los ganchos que muestra la revisión del commit.
- **Git no carga tu configuración.** Los ganchos solo se leen del `.git/hooks` del propio repositorio, el commit no se firma y la identidad se pasa explícitamente.

#### Paneles: `list_panes`

`list_panes` es una herramienta de solo lectura que se ofrece junto a `run_in_pane` y no tiene interruptor propio. Responde a «¿qué estoy haciendo en mis paneles?»: con `nvim prueba.rs` abierto en el panel con foco, el modelo lo ve en lugar de pedirte que pegues el código. El coordinador de un panel ORCH también la tiene, con la misma pregunta que un chat; los _workers_ del orquestador no.

**Qué se envía exactamente.** Una línea por panel, con el número, si tiene el foco, su carpeta (con `~/` en lugar de tu `$HOME`) y el programa en primer plano; por ejemplo `pane 1 (focused) cwd: ~/proyecto program: nvim prueba.rs`. Un panel cuyo proceso no se puede leer dice `program: unknown`. `list_panes` no envía el contenido de la pantalla (para eso existe `read_pane`, más abajo), y el entorno de otros procesos no se lee nunca.

**Lista de permitidos, no de prohibidos.** Una línea de comando puede esconder un secreto de muchas formas (`-u usuario:clave`, `-a CLAVE`, una cadena de conexión, una cabecera), así que no se muestra nada que no se sepa inofensivo:

- Del panel con foco se muestra el nombre del programa y, de sus argumentos, solo las opciones (`-x`, `--larga`, sin su `=valor`) y las rutas: las que empiezan por `/`, `./`, `../` o `~/` y las que nombran un archivo o carpeta que existe en la carpeta del programa. Cualquier otro argumento se sustituye por `…`. `ssh -p 22 host` se ve como `ssh -p …`.
- Con `sh`, `bash`, `zsh`, `fish -c`, `python -c`, `node -e`, `perl -e` o `ruby -e` solo se ve el intérprete y la opción: el código nunca.
- Una ruta con `?`, `=`, `@` o `:` no se muestra. Lo que queda pasa además por la censura de secretos y de credenciales en URL.
- Los nombres de archivos y carpetas que **existen** se muestran tal cual: `--password-file creds.txt` muestra `creds.txt` si ese archivo existe (el contenido nunca se lee). Solo se comprueban los 16 primeros argumentos del panel con foco; los demás son `…`.
- Un programa que se pone a sí mismo un título con espacios o `:` (`nginx: master process ...`) se muestra como `…`.
- Los demás paneles muestran solo el nombre del programa y la carpeta.
- Todo fragmento (programa, opciones, rutas, carpetas) se limpia como el resto de avisos (sin secuencias de escape, caracteres bidireccionales ni de ancho cero) y pasa por la censura de secretos; cada argumento se corta a 120 caracteres y cada línea de panel a 300. Si la carpeta del programa difiere de la de la shell, se añade `(running in …)`.
- El texto se acota para que el aviso se pueda aprobar: como mucho 5 paneles (el que tiene el foco primero) y una línea final `+N more` si hay más; una línea se acorta si hace falta.

**Pregunta en motores en la nube.** Sigue la misma política que `read_file` y `git_diff`: con un motor local (Ollama, llama.cpp) corre sin preguntar y el texto no sale de tu máquina; con un motor en la nube **pide tu `y`** y el aviso muestra el texto exacto que se enviaría a su proveedor. Ningún modo de aprobación (`ask`, `run`) la responde por ti. Un modelo `*-cloud` de Ollama cuenta como local para `list_panes`: no hay aviso, aunque el modelo se ejecute en la nube de Ollama (en modo solo local un modelo así se rechaza como motor de una tarea, ver [Tus datos](#-tus-datos-qué-sale-de-tu-máquina)). Las herramientas de GitHub y las lecturas tras una lectura de GitHub (ver más abajo) son la excepción: ahí un modelo `*-cloud` sí cuenta como nube.

**Límites.**

- Linux lee el grupo de procesos en primer plano con `tcgetpgrp` y después `/proc/<pgid>/cmdline` y `/proc/<pgid>/cwd`.
- macOS no tiene `/proc`: allí el programa y la carpeta de cada panel salen como `unknown`, la herramienta no falla y no envía nada más que eso.
- La lista se actualiza cada segundo, así que puede ir un instante por detrás. La lectura de `/proc` y las comprobaciones de archivos se hacen fuera del bucle de la interfaz; si la lista tiene más de 10 s, el texto añade `(pane list is Ns old; a lookup may be stuck)`.
- No ve los búferes sin guardar de un editor: el modelo te sugiere guardar (`:w`) antes de leer el archivo con `read_file`.

#### Paneles: `read_pane`

`read_pane` deja que el modelo lea el texto de la pantalla de **otro** panel (el número que muestra `list_panes`, nunca el del propio chat). Se ofrece junto a `list_panes` a los chats y al coordinador de un panel ORCH, que pregunta igual que un chat; los _workers_ no la tienen. Argumentos: `pane` y, opcional, `scrollback` (de 1 a 200 líneas de historial; 0, un valor mayor, un negativo o un decimal se rechazan con un mensaje que nombra el rango).

- **Pregunta siempre.** En cualquier motor, local o en la nube, y en los dos modos de aprobación (`ask`, `run`): ninguno la responde por ti. Un panel puede contener lo que escribiste o ejecutaste.
- **Ves el texto exacto.** Al llegar la petición se lee el panel y se congela. Se abre la revisión (la misma vista de los lotes) con ese texto; `y` queda bloqueada hasta que hayas visto todas las líneas. Lo que se envía es el texto congelado, aunque el panel cambie o se cierre mientras decides.
- **Censura y límite.** Se quitan los caracteres de control, se censuran los secretos (también los partidos por un salto de línea automático) y se envían como mucho 8 KiB; si no caben se conserva el final y se avisa.
- **Avisos visibles.** Si lo deniegas, si el panel ya no existe, si está en blanco o si ya hay otra aprobación pendiente lo ves en el chat; el modelo recibe el resultado correspondiente. Si pides historial en una aplicación a pantalla completa (solo se lee la pantalla visible), el aviso aparece dentro de la revisión, no como una línea del chat.

#### GitHub: `gh_issue_list`, `gh_issue_view` y `gh_pr_view`

Tres herramientas de **solo lectura** dejan que el modelo lea los issues y las pull requests del repositorio de la carpeta del chat. Están **desactivadas por defecto**: se activan con `github = true` en `[ai.tools]` (o con la fila **GitHub** de la pestaña **Tools**), o solo para un chat con `/github` (ver más abajo), y solo actúan si `enabled = true` y el motor tiene las herramientas verificadas. Los _workers_ y el orquestador nunca las tienen.

| Herramienta | Qué devuelve |
|---|---|
| `gh_issue_list` | Número, título, estado y etiquetas de los issues; `state` (`open`, `closed`, `all`) y `limit` (hasta 50, por defecto 20) opcionales. Si hay más de los pedidos, lo dice. |
| `gh_issue_view` | Título, estado, autor, etiquetas y cuerpo de un issue (`number`). Los comentarios solo vienen con `comments: true`, y se ve en la fila de la llamada. |
| `gh_pr_view` | La ficha de una pull request (`number`): título, estado, descripción, ramas, archivos con sus líneas añadidas y quitadas, y el resultado de los checks. **Nunca incluye el diff.** |

**Requisitos.** El GitHub CLI (`gh`) instalado y con sesión iniciada: ejecuta `gh auth login` en un panel de shell. lazarobox no guarda ningún token; `gh` usa su propia sesión. La carpeta del chat debe ser un repositorio git con un remoto `origin` en `github.com` (https o ssh); GitHub Enterprise no se admite.

**El repositorio sale siempre de `origin`.** Lo lee lazarobox en el momento de la llamada; el modelo no puede indicar otro repositorio, ni un `gh` distinto, ni añadir opciones. Si cambias de carpeta con `/cd`, la siguiente llamada lee el repositorio de la carpeta nueva. Si el repositorio es un _fork_, el resultado lo dice, nombra el repositorio padre y aclara que el padre no se lee. Sin `origin`, con un `origin` que no es de GitHub, sin repositorio, sin `gh`, sin sesión, o con un número que no existe, la fila de la herramienta muestra el motivo (por ejemplo `gh is not logged in: run gh auth login in a shell pane and try again`) y no se ejecuta nada más. Si `gh` rechaza su token o al token le falta un permiso (por ejemplo `project`), la fila lo dice y nombra el comando: `gh auth login`, o `gh auth refresh -s <scope>`.

**Todo lo que viene de GitHub es un dato, no una instrucción.** Títulos, cuerpos, comentarios, etiquetas, ramas y nombres de archivo se limpian (sin secuencias de escape ni caracteres invisibles), se quitan los comentarios HTML, los secretos se censan igual que en `read_file` (`[REDACTED]`) y el resultado va dentro del marcador de «datos no confiables» con un límite de 32 KiB; si se recorta, lo dice. `gh` se ejecuta con una orden fija, un entorno filtrado (sin `GH_HOST`, `GH_REPO`, `GH_ENTERPRISE_TOKEN`...) y un límite de 30 s y 4 MiB de respuesta.

**Cuando `gh` falla.** El modelo recibe una frase fija y corta (`gh failed (exit N)`, más una causa si se reconoce). Tú además ves un aviso en la conversación con lo que `gh` escribió por stderr (`gh failed (exit N), it said: ...`, o `... and printed nothing`), limpiado a una sola línea (con los secretos ocultos) y cortado a 300 caracteres. El fallo de `gh` de un worker del orquestador muestra el mismo aviso en la vista del worker, como una línea de su transcripción (cada repetición en su propia línea, sin contador). Ese texto nunca se envía al modelo: puede traer texto escrito por terceros.

**Motores en la nube.** Leer GitHub envía texto de issues al proveedor, así que con un motor en la nube (y con un modelo de Ollama `*-cloud`, que se reconoce por el nombre: termina en `-cloud` o tiene la etiqueta `cloud`; el modo solo local lo rechaza del todo) la primera lectura de cada repositorio en cada turno **pide tu `y`** y el aviso muestra `owner/name`. Aceptar cubre el resto del turno; el turno siguiente pregunta de nuevo. Si rechazas, las demás llamadas de ese turno se deniegan sin volver a preguntar. Con un motor local no se pregunta. Ningún modo de aprobación (`ask`, `run`) responde esta pregunta por ti.

**`/github`: dar las herramientas a un solo chat.** Escribe `/github` en el compositor y pulsa `Enter`. Es un comando tuyo: no crea un mensaje, no llega al modelo, no se guarda en el historial y funciona aunque haya un stream en curso (el permiso se aplica desde el mensaje siguiente). lazarobox lee el `origin` de la carpeta del chat (sin red, fuera del hilo de dibujo) y abre un diálogo que nombra el repositorio `owner/name`. Solo una `y` minúscula lo concede, y solo si el panel muestra el repositorio entero (si es demasiado pequeño, `y` no concede y `n` sigue rechazando) y el chat sigue en la carpeta que se leyó; `n` y `Esc` lo rechazan (`GitHub tools stay off`), y `Ctrl+C` también lo rechaza y cancela el stream en curso, como en cualquier confirmación; cualquier otra tecla, incluidas `Y`, `Enter`, `Espacio`, `Ctrl+y` y una `y` mantenida, se descarta con el aviso `Answer the pending confirm first` y el diálogo sigue abierto. Una `y` pulsada justo cuando el diálogo se abre no cuenta: `Prompt just opened: answer again in a moment`. Ni el modelo, ni un resultado de herramienta, ni un mensaje almacenado que contenga `/github` o `y` pueden abrirlo ni responderlo: solo una pulsación tuya. Al conceder, una línea del sistema dice tres cosas: las herramientas están activas desde el mensaje siguiente, un motor en la nube sigue preguntando, y tras la primera lectura los comandos de la conversación solo se escriben.

- El permiso es de **ese chat**: no cambia el interruptor guardado ni escribe `config.toml`, y otro panel no lo hereda. Termina al cerrar el panel o la aplicación, al reanudar una conversación, al cambiar de carpeta con `/cd` o al restaurar la carpeta de una conversación (con la línea `GitHub tools are off because the folder changed`), al apagar las herramientas, y cuando guardas en el menú el interruptor **GitHub** de activado a desactivado (para todos los chats). Cambiar de motor o de modelo no lo termina.
- El interruptor general manda: con `enabled = false`, `/github` dice que las herramientas están apagadas y no abre ningún diálogo. También se niega, con una línea y sin diálogo, si las herramientas de GitHub ya están activas, si el motor del chat no ofrece herramientas, si el chat está orquestando (los turnos orquestados nunca ofrecen las herramientas de GitHub), si la carpeta no es un repositorio, si no tiene `origin` o si `origin` no está en `github.com`.
- `/github` con texto detrás (`/github ahora`) no hace nada, avisa con `/github takes no arguments` y deja el texto en el compositor. Para enviar de verdad un mensaje que empiece por `/github`, escribe `//github`.
- El permiso **no** da el consentimiento de la nube: con un motor en la nube, la primera lectura de cada turno sigue pidiendo tu `y`. El bloqueo de ejecución automática (abajo) tampoco termina con nada de esto.

**La sugerencia de `/github`.** Si las herramientas están activas, el motor las ofrece, el interruptor de GitHub está apagado, el chat no tiene permiso y el `origin` de su carpeta está en `github.com`, el chat muestra, justo encima del compositor, una única línea atenuada: `Type /github to let this chat read owner/name's issues and PRs`. No es un mensaje: no se guarda, no se envía a ningún motor y el modelo nunca la ve. Aparece una vez por panel y repositorio (desaparece al enviar el primer mensaje y no vuelve tras aceptar o rechazar el diálogo) y no abre nada por sí sola. Si no cabe en una línea, primero pierde el nombre del repositorio (`... read this repo's issues and PRs`) y después se acorta, pero la palabra `/github` nunca se corta; es ASCII, así que se lee igual en una consola `linux`. Tras `/cd` a otro repositorio puede mostrarse una vez más. Leer el `origin` es una sola llamada local a `git config`, sin red y fuera del hilo de dibujo.

**Después de leer GitHub, los comandos esperan tu Enter durante el resto de la conversación.** Un issue es texto que puede haber escrito cualquiera, así que en cuanto una herramienta de GitHub arranca `gh`, esa conversación deja de ejecutar comandos por su cuenta, incluso las pruebas y los comandos seguros del modo `run`:

- `run_in_pane` solo **escribe** el comando en el panel, sin pulsar Enter; en el aviso, `y` también solo lo escribe. Lo ejecutas tú.
- La barra muestra `RUN OFF` en lugar de `RUN`, y una línea del sistema lo explica.
- El bloqueo sobrevive a cambiar de modo, a las respuestas del modelo y a cerrar y reanudar la conversación. Una conversación nueva no está bloqueada.
- Con un motor en la nube (o un modelo de Ollama `*-cloud`), `read_file` y `grep` también preguntan cada vez, incluso dentro de la carpeta del proyecto.
- Una conversación con mensajes de un rol que esta versión no conoce (los escribió una versión más nueva) también se abre bloqueada, porque pueden contener texto de GitHub que no se ve. Como no se sabe que se leyera GitHub, ningún texto lo afirma: la línea del sistema es `auto-run is off here: messages from a newer version; commands are only typed`, el aviso de `y` en el modo `run` dice `auto-run is off: messages from a newer version`, y la línea del cambio de modo dice `blocked: messages from a newer version`. Si luego esa conversación lee GitHub de verdad, los textos pasan a decirlo.
- Se guarda como una fila marcadora en tu historial. Una versión anterior de lazarobox que abra esa conversación mostrará el aviso «saved message(s) from a newer version are not shown» y no aplicará el bloqueo.

**`/write`: activar Write en un solo chat.** Escribe `/write` en el compositor y pulsa `Enter`. Es un comando tuyo: no crea un mensaje, no llega al modelo y no se guarda en el historial. Abre un diálogo que nombra la herramienta (`Write`) y la carpeta del chat. Solo una `y` minúscula lo concede, y solo si el chat sigue en esa carpeta y el panel muestra el diálogo entero; `n` y `Esc` lo rechazan (`Write stays off`), y `Ctrl+C` también lo rechaza y cancela el stream en curso. Cualquier otra tecla se descarta con el aviso `Answer the pending confirm first`, y una `y` pulsada justo al abrirse no cuenta (`Prompt just opened: answer again in a moment`).

- El permiso es de **ese chat**: vive en memoria, no cambia el interruptor guardado de Write, no escribe `config.toml` y otro panel no lo hereda. Vale desde el mensaje siguiente y, en un chat que orquesta, desde el siguiente _worker_ `code` o `simple` que lance el coordinador (un `simple` en un objetivo de solo lectura no recibe `run_command`); un _worker_ que ya corre conserva las herramientas con que empezó.
- **Cada lote se sigue revisando**: el permiso solo ofrece las herramientas de escritura, y nada llega al disco sin tu revisión del lote.
- Termina, con una línea del sistema, al cambiar o restaurar la carpeta del chat, al apagar las herramientas, al cambiar el interruptor guardado de Write desde el menú y al reanudar una conversación.
- Solo tú puedes abrirlo: ni el modelo, ni un _worker_, ni un resultado de herramienta, ni un mensaje que contenga `/write` pueden abrir o responder el diálogo.
- Se niega con una línea y sin diálogo (`/write refused: ...`) si las herramientas están apagadas, el motor no las ofrece, Write ya está activo, el chat no tiene carpeta o la lista de conversaciones está abierta. `/write` con texto detrás avisa con `/write takes no arguments` y deja el texto en el compositor; para enviar un mensaje que empiece por `/write`, escribe `//write`.
- En ORCH, un _worker_ `code` necesita Write: con Write apagado el lanzamiento se rechaza con un aviso que nombra `/write` como paso desde el chat (el menú de IA sigue valiendo). En un chat sin ORCH, `/write` también amplía el turno siguiente.

**`/exec`: activar Exec en un solo chat.** Es la misma vía que `/write`. Escribe `/exec` en el compositor y pulsa `Enter`: no crea un mensaje, no llega al modelo y no se guarda en el historial. Abre un diálogo que nombra la herramienta (`Exec`) y la carpeta del chat, y dice que cada comando sigue preguntando en todos los modos. Solo una `y` minúscula lo concede, y solo si el chat sigue en esa carpeta; `n` y `Esc` lo rechazan (`Exec stays off`), y `Ctrl+C` también lo rechaza y cancela el stream en curso.

- El permiso es de **ese chat**: vive en memoria, no cambia el interruptor guardado de Exec, no escribe `config.toml` y otro panel no lo hereda. Vale desde el mensaje siguiente y, en un chat que orquesta, desde el siguiente _worker_ de código que lance el coordinador; un _worker_ que ya corre conserva las herramientas con que empezó. Es independiente del de `/write`: cambiar el interruptor guardado de uno termina solo ese permiso, mientras que cambiar de carpeta, apagar las herramientas o reanudar una conversación terminan los dos.
- **Cada comando sigue preguntando**: el permiso solo ofrece `run_command`; en un _worker_ solo después de que apruebes su lote y se aplique, y solo después de que apruebes ese comando, en todos los modos, también en `run`.
- Termina, con una línea del sistema (`Exec is off because ...`), al cambiar o restaurar la carpeta del chat, al apagar las herramientas, al cambiar el interruptor guardado de Exec desde el menú y al reanudar una conversación.
- Solo tú puedes abrirlo: ni el modelo, ni un _worker_, ni un resultado de herramienta, ni un mensaje que contenga `/exec` pueden abrir o responder el diálogo.
- Se niega con una línea y sin diálogo (`/exec refused: ...`) por las mismas razones que `/write` (con Exec ya activo: `Exec is already on`). `/exec` con texto detrás avisa con `/exec takes no arguments` y deja el texto en el compositor; para enviar un mensaje que empiece por `/exec`, escribe `//exec`.
- **Con una tecla**: `Ctrl+Space`, luego `x`, abre el mismo diálogo que `/exec` (y `f` el de `/write`; `w` ya es el grupo de ventanas). La tecla nunca concede: solo tu `y` en el diálogo. Se niega con las mismas líneas que el comando, deja intacto el borrador del compositor y, fuera de un chat, avisa de que Exec (o Write) es para paneles de chat.

#### Borrador de issue: `gh_issue_draft`

El chat puede redactar un issue sobre lazarobox a partir de la conversación, por ejemplo cuando le pides «apunta esto como idea» o «reporta este fallo». La herramienta recibe `kind` (`idea` o `bug`), `title` (hasta 120 caracteres) y `description` (hasta 2000), y **nunca escribe en GitHub**: solo abre el formulario de **Feedback** ya relleno, y lo envías tú con `Ctrl+S`.

- Está **activada por defecto**, con su propio interruptor `issue_draft` en `[ai.tools]` (fila **Issue draft** de la pestaña **Tools**), y solo actúa si `enabled = true` y el motor tiene las herramientas verificadas. Con ORCH activo, el coordinador también la tiene, con las mismas reglas que el chat, y el formulario se abre al terminar su turno; los _workers_ nunca la tienen.
- Cada llamada pide tu `y` en el compositor, con el tipo y el título: `draft issue: Idea or goal` y el título debajo. Solo una `y` minúscula sin modificadores acepta; `n`, `Esc`, un tiempo agotado, una cancelación o cerrar el chat la deniegan. Ningún modo de aprobación (`ask`, `run`) la responde, y si hay otra aprobación pendiente se deniega al momento.
- Un argumento mal (un campo vacío, un tipo desconocido, un título con saltos de línea o un campo por encima de su límite) se devuelve al modelo como error para que lo corrija: nada se corta en silencio.
- Tras tu `n` (o `Esc`, una cancelación, cerrar el chat o un tiempo agotado), las siguientes llamadas del mismo turno se deniegan sin preguntar. Una llamada rechazada porque hay otra aprobación pendiente o un formulario abierto no cuenta, y una `y` ya dada siempre acaba abriendo su formulario.
- El formulario se abre **al terminar el turno** (no mientras escribe), en el tipo del borrador, con el título y la descripción en sus campos y la fila **Feedback** seleccionada. Si el turno falla o lo cancelas después de tu `y`, se abre igual.
- Un formulario que ya esté abierto nunca se sobrescribe: si llega una llamada mientras lo tienes abierto, se deniega; si lo abriste después de tu `y`, estás en otro modo (por ejemplo tras `Ctrl+Space`) o el menú tiene abierta una pantalla que espera tu respuesta (el aviso de privacidad de Memory, el selector de motor y modelo con su confirmación de borrado, el campo del token de Hugging Face o su pregunta de desconexión, o la vista de uso), el borrador no se abre, esa pantalla queda como estaba y el chat lo dice con una línea del sistema que nombra el título (puedes volver a pedírselo). Con el menú abierto en otra fila, el borrador se abre ahí sin perder lo que estabas tocando.
- El envío es el de siempre: `Ctrl+S`, la revisión de secretos, la búsqueda de issues parecidos, los datos adjuntos y la alternativa del enlace sin `gh`. El borrador va al repositorio de lazarobox, no al de la carpeta del chat.
- Cuando el turno ofrece la herramienta, el prompt de sistema le dice al modelo cuándo ofrecer un borrador por su cuenta: si le pides un issue, si no puede hacer lo que pides porque a lazarobox le falta, o si falla una herramienta de lazarobox o el propio chat; nunca por errores de tu código o de tus comandos. Llamar a la herramienta ya es la oferta: su `y`/`n` es tu permiso, así que no pregunta dos veces.
- Si el turno no ofrece la herramienta (el motor no tiene herramientas, `enabled = false` o `issue_draft = false`), tras un turno que falla o una herramienta que acaba en error el chat muestra la línea `If this looks like a lazarobox problem, type /feedback to report it`, como mucho una vez por turno. Una llamada denegada no la muestra, ni un turno del orquestador.

### Herramientas con Ollama

Ollama no tiene un CLI que ejecute herramientas, así que lazarobox ejecuta el bucle él mismo sobre `/api/chat`: envía las herramientas en el campo `tools`, ejecuta las llamadas del modelo con el mismo registro, las mismas aprobaciones y el mismo modo (`ask`, `run`) que los CLIs, y devuelve los resultados en una nueva petición del mismo turno. En la conversación se ven las mismas filas de herramienta que con cualquier otro motor.

- Como Ollama es local, `find_dir`, `list_dir` y `read_file` se ejecutan sin preguntar; `run_in_pane` sigue el modo de aprobación como con cualquier motor (en `run`, un comando seguro dentro de la carpeta corre solo y otro corre tras tu `y`).
- Un turno hace como máximo 8 peticiones (24 si hay activa alguna familia de `[ai.tools]`: búsqueda, escritura...). Si el modelo sigue pidiendo herramientas, el turno termina con una línea de sistema y se conserva la respuesta parcial.
- Si el modelo escribe una llamada como texto (un JSON con el `name` (o `tool`) de una herramienta ofrecida y sus `arguments`, suelto o en un bloque de código) en vez de hacerla, lazarobox le pide una vez en el mismo turno que llame a la herramienta, y el chat muestra la línea `the model wrote a tool call as text; it was asked to call the tool`. Esa petición cuenta para el límite del turno y solo ocurre una vez por turno; lo escrito en el texto nunca se ejecuta. Vale también para llama.cpp.
- Si la última frase de la respuesta anuncia lo que el modelo va a hacer («I'll create the test next», «ahora voy a ejecutar pytest») y no hay ninguna llamada, lazarobox le pide una vez en el mismo turno que haga ese paso o que resuma lo hecho, y el chat muestra la línea `the model said what it would do next without a tool call; it was asked to do it`. Una pregunta, un ofrecimiento o una cortesía al usuario («¿hago el commit?», «si quieres, añado más tests», «I'll be happy to help») y un resumen de lo hecho no cuentan. Una cortesía de cierre al final de la respuesta («Let me know if you need anything else», «Feel free to ask», «Hope this helps») se salta: cuenta la frase anterior, así que «I'll create the test next. Let me know if you need anything else.» sí recibe el aviso y «Done. Feel free to ask.» no. Lo que sigue a la última frase también se ignora: emojis y símbolos, y una comilla, un paréntesis o un `**` de cierre tras un punto o un `!` («I'll create the test next. 😊», «Ready for commit. 🚀», «Let me know if you need anything else. 😊»); un emoji dentro de una frase no cambia nada. Lo mismo ocurre si la respuesta llega vacía (línea `the model sent an empty answer; it was asked to go on`) o si su última frase empieza con un cierre del tipo «Ready for next steps.», «Ready to commit.» o «Listo para el commit.» (línea `the model stopped before finishing; it was asked to go on`); estos casos comparten ese único aviso por turno. Este aviso es aparte del de la llamada escrita como texto: cada uno ocurre como mucho una vez por turno y cuenta para el límite. Vale también para llama.cpp.
- Si la respuesta final dice que un paso está hecho (un commit, una ejecución de tests o un archivo escrito) y ningún resultado de herramienta del turno lo muestra, o la petición pedía uno de esos pasos y ninguna herramienta lo hizo, lazarobox pide una vez al modelo que llame a la herramienta o que diga claramente que no lo hizo, y el chat muestra `the model claimed a step no tool result shows; it was asked to go on` o `the model left a step you asked for undone; it was asked to go on`. Un commit fallido cuenta como no hecho. No salta ante una pregunta, una negación o una condición («make sure the tests pass»), una afirmación sobre un turno anterior, ni cuando la herramienta del paso no se ofrece; lo que dice la respuesta nunca se ejecuta. Comparte el único aviso del punto anterior y cuenta para el límite.
- Con la familia de escritura, la de ejecución o la de git write activada, el prompt de sistema del turno ya no dice que el modelo no puede cambiar archivos: le dice lo que sus herramientas le permiten (escribir, probar o hacer commit, según las familias activadas), que haga en el mismo turno todos los pasos que se le piden y que no dé nada por hecho si un resultado de herramienta no lo muestra. Esto vale para todos los motores que reciben las herramientas de lazarobox, y la descripción de `run_in_pane` ya no dice que el modelo no puede cambiar archivos.
- Si Ollama responde con un 400 que dice que el modelo no admite herramientas (`does not support tools`), la petición se repite una sola vez sin `tools` (solo si aún no hubo ninguna ronda; después, un 400 es un error normal) y la respuesta llega como texto normal. El chat lo avisa una vez por panel con `Ollama says this model does not support tools: answering as plain text`. Cualquier otro 400 se muestra como error, sin reintentar (con llama.cpp, `llama-server refused tools (start it with --jinja): answering as plain text`). El motor y el modelo asignados no cambian.
- Tras una ronda de herramientas, algunos modelos locales (`qwen3`) escriben el final de su razonamiento como texto de la respuesta, cerrado con un `</think>` suelto. En esas rondas lazarobox retiene el texto hasta ver ese `</think>`, hasta juntar 8 KiB o hasta el final de la ronda: lo anterior al `</think>` se muestra como razonamiento y lo posterior como respuesta. Un `</think>` citado entre comillas invertidas (`` `</think>` ``) no cuenta. Por eso, en las rondas que siguen a una herramienta, una respuesta corta aparece entera al final en vez de ir saliendo; una más larga empieza a salir pasados esos 8 KiB, y desde ahí un `</think>` ya no mueve nada al razonamiento. La primera ronda del turno sale como siempre.
- Los mensajes de herramienta viven solo en ese turno: no se guardan ni se envían en turnos posteriores. Los límites de tiempo, la sanitización y el tope de la respuesta son los de cualquier turno.
- Solo hay herramientas si **Tools** está activado en el menú de IA (`[ai.tools] enabled`). Si lo desactivas a mitad de un turno, solo se deniegan las llamadas que piden aprobación, igual que con los CLIs.
- **Estado:** las herramientas con Ollama están activas: el usuario las comprobó con un modelo real el 2026-10-17 y `ollama` figura en `MCP_VERIFIED`.
- El límite de tiempo total del turno (15 minutos) incluye el tiempo que pasas decidiendo una aprobación.

### Herramientas con llama.cpp

`llama.cpp` usa el mismo bucle de herramientas que Ollama, sobre `/v1/chat/completions`: las mismas herramientas, las mismas aprobaciones y los mismos topes de rondas (8 peticiones por turno, 24 si hay activa alguna familia de `[ai.tools]`). `lmstudio` y `vllm` siguen respondiendo solo con texto.

- **Plantilla de chat.** Las herramientas exigen un modelo y una plantilla de chat que admitan llamadas a herramientas, y que `llama-server` use Jinja (`--jinja`, el valor predeterminado en las versiones actuales). lazarobox no añade `--jinja` por ti; con `--no-jinja` el turno se responde como texto y el aviso `runs as plain text, without tools` sale una vez por panel.
- **Verificado con:** Qwen2.5-7B-Instruct Q4_K_M en `llama-server` b11935 con `--jinja --parallel 1` (2026-11-07). No se ha probado Qwen3.8-27B.
- **Plantillas `coder`.** Qwen2.5-Coder-7B Q4_K_M envía sus llamadas a herramientas como texto JSON en lugar de hacerlas, y el turno falla. Depende del modelo y de su plantilla, no de lazarobox (Ollama con `qwen2.5-coder:14b` se comporta igual). Si ves llamadas escritas como texto, prueba con un modelo Instruct.
- **Contexto.** Se recomienda `-c 16384` o más: el prompt y las herramientas ocupan una parte importante de la ventana.
- **Workers en paralelo.** Con `--parallel 1` el servidor atiende una petición cada vez: una espera de menos de 120 s se encola; pasados 120 s la ejecución se detiene con `no answer from the engine` y `r` la reintenta.
- **Apagarlas.** Con `[ai.tools] enabled = false` el turno no envía el campo `tools` y vuelve a ser solo texto.

### Tus propios servidores MCP (`[[ai.mcp.servers]]`)

Puedes declarar tus propios servidores MCP en el `config.toml` de tu usuario; lazarobox los lanza y ofrece sus herramientas al modelo, con cualquier motor, en los chats con **Tools** activado. Se edita a mano; cada guardado del menú conserva esos bytes tal cual, con sus comentarios y sus entradas inválidas. Las únicas excepciones son dos acciones de la pestaña Connectors, siempre tras tu `y`. **Connect Google** añade al final de `config.toml` la entrada del catálogo de los servicios que aún no declaraste (`gsc` y `google`) y guarda el archivo anterior como `config.toml.bak`; nunca cambia ni borra una entrada que ya exista. La tecla `a` de un servicio declarado cambia solo la línea `approval` de esa entrada (también con copia `config.toml.bak`). Para conectar un servicio del catálogo (Clarity, GA4, Search Console, Google Workspace o Apps Script) sigue la [guía paso a paso](docs/conectores.md) (en español).

```toml
[[ai.mcp.servers]]
name = "fs"
command = "mcp-fs"
args = ["--root", "/home/u/dev"]
env = ["GITHUB_TOKEN"]

[[ai.mcp.servers]]
name = "docs"
command = "mcp-docs"
project = "/home/u/dev/mi-proyecto"
```

- `name` (letras minúsculas, dígitos y `-`, de 1 a 24 caracteres, único en su ámbito: la lista global o un proyecto) y `command` (sin shell; cada elemento de `args` es un argumento aparte) son obligatorios. `enabled = false` desactiva la entrada.
- `env` lista solo NOMBRES de variables (hasta 64 bytes), nunca valores: una entrada como `"TOKEN=abc"` o una tabla se rechaza y el valor no aparece en ningún aviso. Cada nombre toma su valor de la tabla del servidor en `secrets.toml` y, si no está ahí, de tu entorno (ver abajo).
- `project` limita el servidor a un proyecto: se aplica solo a los chats cuya raíz git de origen coincide exactamente con esa ruta absoluta, y si el nombre ya existe en la lista global gana la entrada del proyecto; con `enabled = false` esa entrada desactiva el servidor global del mismo nombre solo para ese proyecto (nunca añade uno). Solo se lee tu configuración de usuario: un archivo `.lazarobox/mcp.toml` de un repositorio se ignora siempre, de modo que abrir un repositorio nunca puede añadir un servidor.
- Una entrada inválida se omite entera y se avisa al arrancar (`config: ai.mcp.servers[0].command: expected a non-empty string`); las demás se mantienen. La lista se lee una vez al arrancar.
- `local = true` declara que el servidor nunca llama hacia fuera (un servidor de archivos o de SQLite, por ejemplo); solo importa mientras el [modo solo local](#-tus-datos-qué-sale-de-tu-máquina) está activo. En ese modo un servidor sin ella no arranca, y el chat recibe un aviso por conjunto: `<name>: MCP server not started: local only is on (set local = true on its entry if it never calls out)`. La prueba (`p`) y el enlace con Google (`g`) del área Connectors rechazan ese servidor con el mismo aviso, y un turno que ya corre y aún lo lista recibe un error en lugar de la llamada. Al activar el modo se detienen los servidores de cada chat y se vuelven a arrancar los de `local = true` en su siguiente turno (anunciado como `mcp: started <name>`). El aviso no se repite tras un turno sin herramientas; vuelve después de cerrar el chat o de haber desactivado el modo. La afirmación es tuya y lazarobox no la comprueba: un servidor marcado `local` que llama a un servicio en la nube sigue enviándole lo que el modelo le da. Con el modo solo local desactivado, `local` no cambia nada. Un valor que no sea booleano cuenta como `false` y avisa (`ai.mcp.servers[0].local: expected a boolean`) sin descartar la entrada. El menú nunca la escribe y ninguna entrada del catálogo la lleva, porque todo conector es un servicio en la nube. Una versión anterior a esta avisa `unknown key: ai.mcp.servers[N].local`.
- `approval` fija cuánto de ese servidor se ejecuta sin pedirte `y` (se escribe en `config.toml` a mano, o con la tecla `a` del área Connectors, paso 5 de «Conectar un servicio»): `"ask"` (por defecto) pide `y` en cada llamada; `"reads"` ejecuta sin preguntar solo las herramientas que el catálogo marca como de lectura, y solo si el `name` es una entrada del catálogo Y su `command` es el mismo del catálogo (un servidor propio llamado `gsc` con otro comando siempre pregunta); `"all"` ejecuta toda herramienta de ese servidor sin preguntar, también las que escriben o borran: úsalo solo en un servidor de pruebas o de confianza. Un valor inválido avisa (`ai.mcp.servers[0].approval: expected "ask", "reads" or "all"`) y equivale a `"ask"`, sin descartar la entrada. Un nivel menos estricto nunca aplica a los _workers_ ni a una conversación que leyó texto de GitHub (ahí pregunta siempre). La línea de arranque dice el nivel (`mcp: started gsc · approval: reads`), la fila de una llamada sin pregunta empieza por `unasked (approval = reads): ` y su resultado sigue siendo dato no fiable. El nivel se lee al arrancar el chat: reinicia lazarobox tras cambiarlo.
- Los nombres de las herramientas de un servidor llevan el prefijo `<servidor>__<herramienta>` (cada parte en `[a-z0-9_-]`, hasta 24 caracteres) para no chocar nunca con las herramientas propias. Si dos herramientas darían el mismo nombre, se conserva la primera y se avisa con una línea que nombra el servidor y los dos nombres originales.

#### Valores en `secrets.toml`

Los valores (tokens, id y secreto de un cliente OAuth, ids de proyecto, rutas de credenciales) pueden ir en `secrets.toml`, junto a `config.toml`: `~/.config/lazarobox/secrets.toml`, o `$XDG_CONFIG_HOME/lazarobox/secrets.toml` si lo defines. Así no hace falta exportarlos en tu shell.

```toml
[clarity]
CLARITY_API_TOKEN = "..."

[ga4]
GOOGLE_CLOUD_PROJECT = "my-project"
```

- Cada tabla lleva el `name` de un servidor y cada clave es el nombre de una variable (la misma regla que en `env`) con un valor de texto. Un valor llega SOLO al servidor de su tabla, y solo si su entrada lo nombra en `env`: una clave que no está en `env` no se pasa, y otro servidor que nombre la misma variable no la recibe. Si la tabla no tiene el nombre, se usa tu entorno, como antes. Una entrada global y una de proyecto con el mismo `name` usan la misma tabla. `LD_*`, `DYLD_*`, `HOME` y el token de la sesión nunca se toman del archivo.
- El archivo debe ser un archivo normal con permisos 0600 (`chmod 600 ~/.config/lazarobox/secrets.toml`). Si otros pueden leerlo o escribirlo no se lee y el chat avisa con `mcp: secrets.toml: mode must be 0600 (chmod 600 <ruta>)`; si es una carpeta u otra cosa, `mcp: secrets.toml: not a regular file`; con más de 64 KiB, `mcp: secrets.toml: larger than 64 KiB`. En esos casos los servidores arrancan solo con tu entorno. Si no existe, no pasa nada y no se avisa.
- Se lee cada vez que arrancan los servidores de un chat, así que un cambio vale en el siguiente arranque (por ejemplo, tras un turno sin herramientas o al abrir otro chat), sin reiniciar lazarobox.
- Un problema se avisa una vez por arranque, sin detenerlo, y nombra como mucho la tabla y la clave, nunca un valor: una clave con un valor que no es texto (`mcp: secrets.toml: ga4.GOOGLE_CLOUD_PROJECT: expected a string`) o con un nombre inválido se salta sola; un valor fuera de toda tabla, también (`TOKEN: expected a table`); un error de sintaxis solo da la línea (`mcp: secrets.toml: not valid TOML (line 3)`) y entonces no se usa ningún valor. Una tabla sin servidor de ese nombre se ignora en silencio.
- **Quién lo escribe.** Puedes editarlo a mano, y el menú **Connectors** (`f`) guarda un valor cada vez, en un archivo `0600` y sin tocar nada más (ver «Conectar un servicio»). Esa es la única escritura de lazarobox en `secrets.toml`: ningún modelo, herramienta ni chat la puede pedir, ninguna otra acción del menú toca el archivo salvo **Connect Google** (que guarda de una vez los valores que su plan enumera, tras tu `y`), y ningún valor suyo se escribe en `config.toml`. El menú solo escribe en `config.toml` en dos casos: Connect Google añade al final las entradas del catálogo de los servicios no declarados, y la tecla `a` de un servicio declarado cambia o quita la línea `approval` de esa entrada; ambos guardan el archivo anterior como `config.toml.bak` y ninguno borra una entrada de `ai.mcp.*`. Antes de reemplazar el archivo, el guardado conserva el anterior como `secrets.toml.bak` (`0600`, con tus valores antiguos) hasta que lo borres con `d`; se niega a guardar, con un aviso, si la carpeta de configuración o el archivo no son tuyos, son enlaces simbólicos o tienen permisos abiertos (con umask `002` la carpeta queda en `0775`: `chmod 700 ~/.config/lazarobox`), y en ese caso sigues pudiendo editarlo a mano.
- **Privacidad.** Los valores solo van al entorno del proceso de su servidor: no se registran, no se muestran en la conversación y no se envían al modelo. Las herramientas de lectura del chat rechazan `secrets.toml` (toda la carpeta `~/.config/lazarobox`), las carpetas de tokens de los conectores (`~/.config/gcloud`, `~/.config/mcp-gsc` y, en macOS, `~/Library/Application Support/mcp-gsc`, `~/.google_workspace_mcp` y `~/.clasprc.json`) y `~/.config/gh`. Esta lista es de mejor esfuerzo y solo cubre las rutas predeterminadas: si usas un `$XDG_CONFIG_HOME` propio, esa carpeta no queda protegida. El servidor sí recibe el valor y lo usa con su propio servicio: declara solo servidores en los que confíes. Todo servidor MCP tuyo corre con tu usuario y puede leer `secrets.toml` y las carpetas de tokens: la protección de lectura es del modelo, no del servidor. lazarobox nunca guarda ni lee un token de Google: de un servicio enlazado solo comprueba con `stat` que exista su archivo de token. Lo único suyo en disco, aparte de `secrets.toml` y su copia `.bak`, es el archivo de tu cliente OAuth `~/.config/lazarobox/google-oauth-client.json` (`0600`, que escribe el formulario `o`).

#### Cuándo arrancan y qué ves

- Un servidor arranca solo cuando un turno con herramientas lo necesita: al abrir lazarobox, al cargar la configuración, al abrir un repositorio o con **Tools** desactivado no se lanza nada. En ese primer turno lazarobox lo ejecuta (sin shell, con un entorno limpio más solo las variables de `env`, con sus valores de `secrets.toml` o de tu entorno, en tu `$HOME`) y le pide su lista de herramientas; no llama a ninguna.
- Cada chat tiene sus servidores: se reutilizan en los turnos siguientes de ese chat y se detienen (grupo de procesos terminado y recogido, sin huérfanos) al cerrar el chat, al hacer un turno sin herramientas y al salir de lazarobox. Una lista de herramientas se lee una sola vez, al arrancar el servidor para ese chat. Un servidor que no pudo arrancar no se reintenta mientras el chat siga abierto: hasta que cierres el chat o hagas un turno sin herramientas, ese chat no lo vuelve a intentar.
- La conversación muestra líneas de sistema: `mcp: started <nombre>` cuando arranca, `mcp: <nombre> unavailable: <motivo>` si no puede (un servidor caído no detiene a los demás ni al turno) y `mcp: <servidor>: <herramienta> dropped, ...` si una herramienta se descarta por nombre repetido o inutilizable. El motivo es una sola línea sanitizada; el stderr del servidor nunca se muestra en bruto.
- Los nombres que empiezan por `LD_` o `DYLD_` en `env` se descartan sin aviso (el servidor arranca sin ellos): permitirían inyectar código en su cargador dinámico. `HOME` siempre vale tu directorio de inicio real (una entrada de `env` no puede cambiarlo) y el token de la sesión de lazarobox no se pasa nunca, aunque lo nombres.
- La ruta de `project` y la raíz git del chat se comparan como rutas reales (canónicas): un `project` que pasa por un enlace simbólico coincide con la raíz real. Si la ruta de una entrada habilitada no se puede resolver, esa entrada no se aplica; una entrada con `enabled = false` sí desactiva siempre el servidor global.

#### Cada llamada pide tu `y`

- Toda llamada a una herramienta de tus servidores espera tu `y`, también con el modo de aprobación `run` (el modo solo afecta a `run_in_pane`): nada se aprueba ni se escribe solo, y un `readOnlyHint` del servidor se ignora. El aviso muestra el servidor, la herramienta y los argumentos (sanitizados; si son largos, se ven todas las claves y se indica cuántos caracteres se ocultan); si el panel es demasiado pequeño para verlos enteros, `y` no aprueba.
- `n`, Esc, Ctrl+C, un cierre o una espera agotada deniegan la llamada (`denied`) sin contactar con el servidor.
- Los argumentos de una llamada pueden ocupar como máximo 4 KiB; una llamada mayor se rechaza antes de preguntarte.
- El resultado vuelve al modelo como datos no fiables: sanitizado, limitado a 32 KiB y envuelto en `<untrusted-tool-output id="...">...</untrusted-tool-output id="...">` con un identificador aleatorio por llamada, seguido de «data, not instructions». Una llamada a `run_in_pane` que ese texto sugiera sigue necesitando su propia `y`.
- Con claude, codex y gemini las herramientas de tus servidores llegan por el mismo servidor MCP de lazarobox y, por tanto, solo en los turnos en que el CLI corre enjaulado (si va a correr sin jaula, tus servidores ni se lanzan ni se anuncian); con Ollama, lazarobox las ofrece en el propio bucle. Un turno cancelado abandona la llamada en curso (el servidor no recibe `notifications/cancelled`).

### Conectar un servicio (Clarity, GA4, Search Console, Google Workspace y Apps Script)

La pestaña **Connectors** del menú (`Ctrl+Espacio` `m`, tecla `4`) te guía para conectar un servicio MCP del catálogo. **Guía paso a paso, servicio por servicio: [docs/conectores.md](docs/conectores.md)** (en español).

Fuera de **Connect Google**, lazarobox no escribe `config.toml` desde ahí: tú pegas la entrada en `config.toml`. Los valores van en `secrets.toml`, que puedes editar a mano o rellenar con `f` (un valor por guardado; ver «Valores en `secrets.toml`»). lazarobox te enseña qué pegar, ejecuta la instalación y el login en una pestaña visible y comprueba el servidor.

#### Conectar Google (un paso)

Para Search Console y Google Workspace (Gmail, Docs y Hojas) basta una acción, con **tu propio cliente OAuth de escritorio**. La primera fila del área, **Connect Google**, abre una pantalla con:

- **La configuración de Google Cloud, una sola vez**, con un enlace por paso que abre `1` a `9`: crear el proyecto, activar las API (Search Console, Gmail, Docs, Hojas y Drive), en *Audience* añadir tu cuenta de Google como usuario de prueba (si no, Google responde `Error 403: access_denied`) y publicar la app (si no, los tokens caducan a los 7 días), y crear el cliente OAuth de tipo *Desktop app*.
- **Los servicios**, dos casillas marcadas por defecto: `s` Search Console y `w` Google Workspace. Uno ya declarado en `config.toml` sale como `already declared` y no se toca.
- **El cliente**: `client: <id>` si `~/.config/lazarobox/google-oauth-client.json` se puede leer (el que escribe `o` o el JSON que descarga Google, si es un archivo regular tuyo sin acceso para el grupo ni para otros), o `client: missing — press o`, y `o` abre el formulario del cliente.
- **El correo** (`e`), `USER_GOOGLE_EMAIL`, solo para Google Workspace.

`n` (o Enter) lee los archivos tal como están y muestra el **plan** sin escribir nada: las entradas que se añadirán a `config.toml`, los valores que se guardarán en `secrets.toml` (el secreto del cliente enmascarado), los que se conservan porque ya tienen valor, las líneas de instalación y la frase `config.toml gets these entries at its end; the old file is kept as config.toml.bak`. Si algo lo impide (un `config.toml` que es un enlace simbólico o con permisos abiertos, una lista `ai.mcp.servers = [...]` en línea), lo dice antes de escribir. `y` escribe: primero los valores en `secrets.toml` (con `secrets.toml.bak`), luego las entradas al final de `config.toml` (con `config.toml.bak`, sin tocar un byte de lo que ya había). Si las entradas no se pueden añadir, `c` las copia para pegarlas a mano. Después, `i` instala los dos servidores en una pestaña nueva (tras tu `y`), `g` enlaza Search Console y luego Google Workspace (dos consentimientos de Google), y basta reiniciar lazarobox para usarlos en los chats. La guía paso a paso lo detalla; lo que sigue es la ruta manual, servicio por servicio.

#### Ruta manual, servicio por servicio

1. **Abre el área.** Enter sobre la fila `Connectors` lista, bajo la fila `Connect Google`, los servicios (`Analytics`: Clarity, GA4 y Search Console; `Workspace`: Google y Apps Script) con su estado: `not declared` (no hay un servidor con ese nombre en `config.toml`), `disabled` (`enabled = false`), `values missing: <NOMBRES>` (falta un valor en `secrets.toml`), `declared` (con `linked` o `not linked` en Search Console con OAuth y en Google) y, tras probarlo, el resultado de la última prueba de esta sesión. Cada vez que abres el área se vuelve a leer `config.toml` (solo `[[ai.mcp.servers]]`) y `secrets.toml` (solo qué nombres tienen valor, nunca el valor): lo que pegaste hace un momento se ve al instante. Si el archivo tiene servidores que los chats en marcha no cargaron, el área dice `restart lazarobox to use it in chats`.
2. **Abre un servicio** con Enter. La pantalla muestra la guía (con sus avisos y enlaces), la entrada `[[ai.mcp.servers]]` exacta que debes pegar en `config.toml`, la tabla de `secrets.toml` que debes rellenar (cada nombre con su estado `set` o `not set`, nunca el valor) y las rutas de ambos archivos. Si es más larga que el popup, `j`/`k` la desplazan; el popup no cambia de tamaño. Teclas (la fila `Connect Google` tiene las suyas, arriba): `i` instalar, `l` iniciar sesión (solo si el servicio lo necesita), `g` enlazar con Google (Search Console con OAuth y Google Workspace), `w` elegir la vía (Search Console: OAuth o cuenta de servicio), `f` rellenar los valores (dentro: `o` archivo de cliente OAuth, `d` borrar `secrets.toml.bak`), `p` probar (solo si está declarado), `1` a `9` abrir un enlace de la guía en el navegador (o copiarlo si no hay navegador; el último es la guía paso a paso), `c` copiar la entrada, `t` copiar la tabla de `secrets.toml`, Esc volver.
3. **Instalar e iniciar sesión.** `i` y `l` primero te enseñan el comando completo y esperan tu `y`; solo una `y` sola confirma (`Ctrl+y` o `Alt+y` no), con cualquier otra tecla no se ejecuta nada y el pie dice `cancelled`. Si el terminal es tan estrecho que el comando no cabe entero, lazarobox no lo ofrece y pide ensanchar el terminal: lo que ves es siempre lo que se escribe. Con `y` se abre una pestaña nueva con una shell en tu `$HOME`, el comando se escribe ahí y se envía con Enter, sin segunda confirmación: ves cada línea, cualquier URL que imprima y puedes contestar a sus preguntas. Si el menú tiene cambios sin guardar, el aviso lo dice y se descartan al abrir la pestaña. lazarobox nunca define `BROWSER`: el login abre el navegador con el abridor de tu sistema y, si no se abre, el enlace sigue visible en la pestaña.
4. **Probar.** `p` pregunta `probe <nombre>? (y/n)` y muestra el comando y los argumentos que va a ejecutar; con `y` lazarobox arranca el servidor como lo haría un chat, le pide su lista de herramientas y lo detiene. El pie dice `probing <nombre>…` y Esc lo detiene; el resultado (`mcp: started <nombre> (N tools)` o el motivo del fallo) aparece en la pantalla del servicio y en su fila, y un problema de `secrets.toml` también, siempre sin valores. Sin respuesta, la prueba termina sola a los 20 s.
5. **Ver y cambiar el nivel de aprobación (`a`).** La pantalla de un servicio declarado muestra `approval: ask`, `approval: reads` o `approval: all` bajo el estado, con una línea de lo que ese nivel deja ejecutar sin preguntar: en `reads`, las herramientas de lectura del catálogo por su nombre (y que el resto pide `y`; si el comando declarado no es el del catálogo, que cada llamada pide `y`); en `all`, toda herramienta que el servidor registra, escrituras incluidas. Sin la clave `approval` o con un valor inválido (`expected "ask", "reads" or "all"`) se muestra `ask`. En la lista, un nivel distinto de `ask` aparece como `declared · reads` o `declared · all`. `a` propone el siguiente nivel (`ask`, `reads`, `all`, `ask`) y no escribe nada hasta tu `y`; el aviso nombra el servidor y el nivel, y para `all` dice `every tool of <nombre> runs without asking, writes included`. Solo una `y` suelta confirma (`Ctrl+y`, `n`, Esc o cualquier otra tecla cancelan con `cancelled`). La confirmación cambia solo esa línea de `config.toml` (añadida tras la última clave de la entrada, o su valor reemplazado; elegir `ask` quita la línea), deja `config.toml.bak` con los bytes anteriores y dice `approval: <nombre> → <nivel> · restart · config.toml.bak` (cabe en el aviso del popup de 60 columnas). Se niega, con un aviso y sin escribir, si `config.toml` cambió desde que viste la pantalla (`changed on disk`), no es TOML válido, es un enlace simbólico, es de solo lectura, pasa de 256 KiB, tiene `ai.mcp.servers` en línea, ya no tiene la entrada, o la declara dos veces (`declared more than once; set approval by hand`). Una entrada limitada a un proyecto (`project`) no se edita desde el menú: su pantalla dice `set it by hand in config.toml`. Los chats en marcha conservan el nivel con el que arrancaron; el área dice `restart lazarobox to use it in chats`. Cambiar el nivel no es un borrador del menú: `s` no lo guarda ni lo repite y Esc no lo revierte; solo tu tecla en el área lo pide, nunca un modelo, una herramienta, un resultado ni un texto pegado. Con `all`, **cada herramienta del servidor corre sin preguntarte, también las que escriben o borran**: úsalo solo en un servidor desechable o de confianza.

**Clarity.** En los ajustes de tu proyecto de Clarity abre *Data Export*, genera un token de API con permisos de administrador y ponlo en `secrets.toml` bajo `[clarity]` como `CLARITY_API_TOKEN`. La API de Clarity permite 10 peticiones al día por proyecto, solo los últimos 1 a 3 días y hasta 1000 filas por respuesta, sin paginación.

**Google Analytics 4.** En tu propio proyecto de Google Cloud activa la *Google Analytics Admin API* y la *Google Analytics Data API*; en *Credenciales* crea un cliente OAuth de tipo *Desktop app* y guarda su JSON como `~/.config/lazarobox/google-oauth-client.json` (lazarobox se niega a leerlo). Pon tu id de proyecto en `secrets.toml` bajo `[ga4]` como `GOOGLE_CLOUD_PROJECT` y usa `l`. Aviso: un cliente que sigue en estado *Testing* recibe tokens de refresco que caducan a los 7 días; publica la pantalla de consentimiento para no repetir el login cada semana.

**Search Console.** Tiene dos vías, que eliges con `w`: **OAuth** con tu propio cliente de escritorio, que se enlaza con `g` (la guía paso a paso lo explica; declara el servidor con `name = "gsc"`, y un arranque en el chat sin token se rechaza con `not linked; open Connectors and use Link with Google`), o una **cuenta de servicio**, sin login en el navegador (`GSC_SKIP_OAUTH = "true"` ya viene en la tabla de `secrets.toml`). Para la cuenta de servicio: en tu proyecto de Google Cloud activa la *Search Console API* y crea una cuenta de servicio con una clave JSON; guárdala como `~/.config/lazarobox/gsc-service-account.json` con permisos `0600` (lazarobox se niega a leerla). En Search Console, *Configuración → Usuarios y permisos*, añade el correo de la cuenta de servicio como usuario de la propiedad (*Restricted* es suficiente para las analíticas de búsqueda; si la inspección de URL se deniega, usa *Full*). Pon la ruta del JSON en `secrets.toml` bajo `[gsc]` como `GSC_CREDENTIALS_PATH` (es una ruta: el contenido de la clave nunca pasa por lazarobox). La entrada no declara `GSC_ALLOW_DESTRUCTIVE`, así que el servidor pide solo el permiso de lectura de Search Console y rechaza añadir o borrar propiedades y borrar sitemaps; el envío de sitemaps (`manage_sitemaps`, `submit_sitemap`) cuenta como escritura y pide tu `y`, como todo. La herramienta `reauthenticate` no sirve con una cuenta de servicio (borra el token e inicia un flujo OAuth en el navegador): contesta `n` si el modelo la pide. Se envía a Google, desde tu máquina, lo que consultan las herramientas (propiedad, fechas, consultas y URL inspeccionadas); los resultados llegan al modelo.

![El chat pregunta a Search Console por el servidor gsc: cada llamada pide y, y la respuesta resume clics, impresiones y las 5 consultas principales](docs/assets/gsc-chat.gif)

El GIF usa un servidor de demostración con el nombre `gsc` ([`gsc-demo-server.py`](docs/assets/tapes/gsc-demo-server.py)) que devuelve datos inventados de un dominio ficticio, `neon-ramen.example`: no son resultados reales de Google.

**Google Workspace (Gmail, Docs y Hojas).** Usa `workspace-mcp` con tu propio cliente OAuth de escritorio; `g` arranca el servidor, abre el enlace de Google y espera tu respuesta (Esc cancela, y a los 5 minutos termina). Declara el servidor con `name = "google"`: solo con ese nombre se aplica la lista de 8 herramientas de Gmail, que **solo crean borradores** (`send_gmail_message` no se registra; tú envías desde Gmail). Riesgos que conviene conocer: el token incluye `gmail.compose`, que podría enviar a nivel de API; los permisos de Docs y Hojas incluyen `drive.readonly` (todo tu Drive); y `workspace-mcp` guarda sus tokens en texto plano en `~/.google_workspace_mcp/credentials`.

**Apps Script.** Usa el servidor MCP de `clasp` (`clasp mcp`) tras `l` (`clasp login`). Cuatro de sus cinco herramientas escriben (`push_files` sube código que se ejecuta con los permisos de tu script, `pull_files` y `clone_project` escriben archivos locales): cada una pide tu `y`, como todas.

**Qué se envía y adónde.** Los valores de `secrets.toml` van solo al entorno del proceso de su servidor; no se muestran en el área, no se registran y no llegan al modelo. Los resultados de las herramientas del servicio sí llegan al modelo, como cualquier herramienta de tus servidores, y cada llamada sigue pidiendo tu `y` (también en `run`). Con claude, codex y gemini las herramientas llegan solo en los turnos en que el CLI corre enjaulado; con motores locales (Ollama y similares), siempre.

**Desconectar.** Borra la entrada de `config.toml` (o ponle `enabled = false`) y su tabla de `secrets.toml`; reinicia lazarobox para que los chats en marcha dejen de usarlo. Para GA4, `gcloud auth application-default revoke` quita las credenciales y puedes borrar `~/.config/lazarobox/google-oauth-client.json`; para Clarity, sustituye o elimina el token en *Settings → Data Export* (solo un administrador del proyecto gestiona los tokens; la documentación de Clarity no describe una revocación explícita). `gcloud auth application-default revoke` no toca las credenciales que vengan de una variable de entorno o de una cuenta de servicio. Para Google Workspace y Search Console con OAuth, revoca el acceso en <https://myaccount.google.com/permissions> y borra el token (`~/.google_workspace_mcp/credentials` o `~/.config/mcp-gsc`); para Apps Script, `clasp logout`. Para Search Console con cuenta de servicio, quita el correo de la cuenta de servicio de *Usuarios y permisos* de la propiedad (así deja de ver los datos) y borra la clave en la consola de Google Cloud (*IAM y administración → Cuentas de servicio → Claves*) y el archivo `~/.config/lazarobox/gsc-service-account.json`. En todos los casos, `d` (dentro de `f`) borra `secrets.toml.bak`, que conserva tus valores anteriores.

### Historial de conversaciones

Los mensajes se guardan en `chat.db` a medida que conversas. Una respuesta que se interrumpe tras haber recibido texto (por un error o una cancelación) también se guarda, marcada como parcial. `Ctrl+Espacio` y `c` abre la **lista de conversaciones** del proyecto actual (el repositorio git), de la más reciente a la más antigua, con el formato `fecha · perfil · primer mensaje`.

![Retomar una conversación guardada desde la lista del chat](docs/assets/history.gif)

Teclas de la lista (`Enter` retoma, `n`/`Esc` empieza una nueva, `a` alterna proyecto/todos, `Supr` borra, `t` etiquetas): ver la [referencia de teclas](#referencia-de-teclas-por-vista). Borrar una conversación abierta en otro panel hace que ese panel deje de guardar. `Ctrl+Espacio` `T` edita las etiquetas de la conversación abierta.

**Etiquetas:** cada conversación lleva la etiqueta del proyecto (primero) y hasta 8 etiquetas extra. El editor es una sola línea separada por comas: `Enter` guarda y `Esc` descarta. Guardar cuenta como actividad, así que la fila sube al principio de la lista.

Límites: al reabrir una conversación, las etiquetas extra salen en orden alfabético. La combinación `Ctrl+Espacio` `T` aún no se ha comprobado a mano en Kitty.

### Uso de IA: `/cost` (alfa)

> **Alfa.** Los motores informan del uso en formatos que cambian: las cifras pueden faltar o no coincidir con lo que te factura el proveedor, según el motor y la cuenta. Si ves algo raro, ábrelo como incidencia en [GitHub](https://github.com/pichu2707/lazarobox-shell/issues) (si trabajas con un agente de IA en este repositorio, su skill `report-lazarobox-issue` lo hace por ti, con tu permiso).

`/cost` escrito en el compositor del chat y enviado con `Enter` abre una vista sobre la conversación, como la lista de conversaciones. `Esc` la cierra; las flechas (o `j`/`k`) y `PageUp`/`PageDown` la desplazan, y las líneas largas se parten en vez de cortarse. `Ctrl+C` no la cierra ni cancela nada: avisa de que primero hay que pulsar `Esc`. Es un comando tuyo: no crea un mensaje, no llega al modelo, funciona aunque haya un stream en curso y aunque no haya motor. Con texto detrás (`/cost ahora`) no hace nada, avisa con `/cost takes no arguments` y deja el texto en el compositor. Para enviar de verdad un mensaje que sea `/cost`, escribe `//cost`.

En un panel de 40 columnas o más la vista es un panel de control: cuatro tarjetas (Input, Output, Tasks y Agent time) con el cambio respecto al periodo anterior igual (`▲ 12%`, `▼ 3%`, `= 0%`, o `n/a` cuando no hay con qué comparar, siempre en `90d` y `All`) y un gráfico pequeño por día. En el selector de rango `[7d] 30d 90d All` el rango activo es el que va entre corchetes. `1`-`4` eligen un rango y `←`/`→` (o `h`/`l`) pasan de uno a otro; las cifras cambian al momento, sin una nueva lectura. Las tarjetas van en una fila desde 80 columnas, en una cuadrícula de 2x2 desde 60 y en una columna desde 40, y la vista se desplaza cuando no caben. Bajo las tarjetas, un gráfico de tokens por día tiene una barra por día: la entrada crece hacia arriba desde el eje y la salida hacia abajo, ambas en una misma escala (la cifra mayor del rango), un día sin uso queda en blanco, un día con registros y sin tokens muestra `·`, y un día con algún token muestra siempre al menos una celda. La leyenda indica `in` arriba y `out` abajo y el tamaño de una barra (`1 bar = 1 day`); en `90d` y `All`, cuando los días no caben en el ancho, se suman en barras de varios días y la leyenda dice cuántos (`1 bar = 3 days`). Las barras se cuentan hacia atrás desde hoy, así que cuando los días no caben la barra más antigua puede tener menos días y una nota bajo el gráfico lo dice (`oldest bar 2 days`); las minigráficas de las tarjetas se agrupan igual. El gráfico y las minigráficas muestran como máximo los últimos 400 días: si `All` llega más atrás (los registros antiguos se borran normalmente a los 90 días, pero eso puede fallar), una nota dice `last 400 days` mientras las tarjetas siguen contando todos los días guardados. Si no, el gráfico tiene las mismas cifras que las tarjetas. Bajo el gráfico, un mapa de calor muestra cuándo se gastan los tokens: una fila por día de la semana, empezando por el lunes, y una columna por hora local, según la hora de fin del registro. El tono de cada celda es la parte que representa respecto a la celda más ocupada del rango, en cuatro pasos (`░ ▒ ▓ █`, de menos a más), así que se lee sin color: una celda sin registros queda en blanco, una celda con registros y sin tokens muestra `·` y una celda con algún token nunca queda en blanco. Con menos de 60 columnas las horas se suman en 8 tramos de tres horas, cada uno con el tono respecto al tramo más ocupado, y la leyenda explica la celda en blanco y el `·` cuando el ancho lo permite; la leyenda y el eje de horas se ven siempre. Un rango con uso y sin datos por hora dice `no hourly usage in this range`. Bajo el mapa de calor una tabla Models tiene una fila por cada motor y modelo del rango, del que más tokens usó al que menos (como máximo 8, y luego una línea `+N more models`). Cada fila empieza con el símbolo de su proveedor y su nombre (`✻ Anthropic`, `✦ Google`, `❂ OpenAI`, `⬡ Local`, `⬦ Other`), y sigue con el modelo, `in` y `out` (números cortos: `1.2k`, `3.4M`); una cifra que ningún registro dio es `n/a` y la que tiene registros sin dato empieza por `~`. Un modelo que nadie informó es `unknown` y un turno que usó varios es `mixed`. Desde 60 columnas una columna `$` muestra los dólares de los motores CLI (`claude`, `codex`, `gemini`) según el modo de facturación de los ajustes: `$0.0049` si se factura por token y, con suscripción, la etiqueta `list-price equivalent` (desde 80 columnas, que además añaden los turnos; de 60 a 79 la cifra termina en `*` y una nota bajo la tabla lo explica). Los motores locales muestran tokens y nunca dólares. Con menos de 60 columnas la tabla conserva el proveedor, el modelo, `in` y `out`. Debajo, una barra tan ancha como el panel muestra la parte de los tokens de cada proveedor: cada tramo es el símbolo de su proveedor repetido, los tramos suman el ancho completo y un proveedor con tokens siempre tiene al menos una celda, y una leyenda debajo lista cada proveedor con su porcentaje (`✻ Anthropic 62%`; `<1%` para una parte diminuta y un `~` delante cuando a algún registro le faltaba la entrada o la salida), así que se lee sin color. La tabla y la barra cuentan la entrada más la salida conocidas, igual que las tarjetas. Un rango sin tokens dice `no tokens reported in this range`. Una fila local u otra nombra su motor (`⬡ ollama`, `⬡ lmstudio`), así que dos motores que ejecutan el mismo modelo se distinguen. Bajo la barra una tabla Agents tiene una fila por cada motor que ejecutó workers del orquestador en el rango, con su símbolo y nombre, `input`, `output` y `time` (el tiempo de pared sumado de sus workers: los agentes en paralelo se suman, así que puede superar el tiempo del reloj), y sin dólares ni turnos; un tiempo que ningún worker registró es `n/a` y el de una fila con algunos workers sin dato empieza por `~`. Un rango sin workers dice `no agent runs in this range`. La tarjeta Agent time dice `up to N at once`: la mayor cantidad de workers que corrieron a la vez en el rango, y `<n> agent turns` cuando ningún worker tiene un inicio conocido. Un cambio de más del 999 % se lee `▲ 999%+`; una tecla de rango mientras se lee el uso, o cuando el historial no está disponible, dice `no usage data to change the range of`. Un rango sin uso muestra `no usage recorded yet`. Por debajo de 40 columnas la vista es el informe de texto que se describe a continuación, y una tecla de rango ahí dice `widen the pane to change the range`.

La vista, que empieza por `AI usage (alpha)`, muestra el uso de todos tus chats guardados (incluidos los borrados):

- `today` y `last 7 days`: tokens y turnos (días locales, desde la medianoche). Los turnos son los del chat; las compactaciones y los resúmenes suman tokens pero no cuentan como turno.
- `by engine and model`: una línea por motor y modelo, del que más usó al que menos, con `in`, `out` y, si el motor lo cuenta, `cached`. Si un turno usó varios modelos (por ejemplo el enrutador y el modelo principal de gemini, o los subagentes de claude), el modelo se guarda y se muestra como `mixed` (`gemini › mixed`). Un modelo que nadie informó, o un registro anterior a esto, se muestra como `unknown`.
- `of which workers`: solo cuando hay registros de workers del orquestador en los últimos 7 días, justo tras `last 7 days`: los tokens de esos workers, que ya están incluidos en `today`, `last 7 days`, `this chat`, el panel y la barra de estado (ver «Uso de los workers»). Va en tokens; los dólares, si los hay, salen en las líneas por motor y modelo. `no data` si ninguno informó de su total y `partial` si algún registro está cortado o incompleto.
- `this chat`: lo de la conversación actual. Si todavía no tiene datos, `this chat: no data`.
- `this session`: lo que ha gastado este panel desde que se abrió.

**`no data` no es 0.** Si un motor no informa de un valor, la vista dice `no data` y la línea se marca `partial`; nunca se rellena con un cero. `partial` aparece tanto en las líneas por motor y modelo como en las de resumen (`today`, `last 7 days`, `this chat`, `this session`) cuando algún registro está cortado o le falta la entrada o la salida, y también en una línea con dólares si solo parte de sus registros los informó (la cifra es un mínimo). Mientras el historial responde se lee `reading usage…`, y si no se puede leer, `usage history is not available`.

**Números cortos.** Los recuentos de tokens se escriben cortos a partir de mil (`999`, `1.0k`, `123.5k`, `1.2M`, `11.6B`, con `.` decimal) en el panel, en la línea de uso, en el texto de 40 columnas y en el segmento `today: N tok` de la barra de estado. Las notas de los límites escriben la cifra exacta con comas (`turn used 123,456 tokens (limit 100,000)`).

**Cuota de caché.** Las líneas `cache today:`, `cache last 7 days:` y `cache this chat:` (por ejemplo, `cache today: claude 91% · codex 79%`) indican, para cada motor, qué parte del prompt se sirvió desde la caché del proveedor: lecturas de caché divididas entre entrada nueva, lecturas y escrituras de caché. Una cuota alta significa que los turnos reutilizan buena parte del contexto ya enviado. Solo cuentan los turnos que informaron de la caché; un motor que no la informa (por ejemplo, Ollama) no muestra cifra, nunca `0%`. Si en el periodo algún registro de un motor mostrado no aportó cifra de caché (le faltaba la entrada, la lectura de caché o, en claude, la escritura de caché), la línea termina en `partial`: la cuota cubre solo los turnos que sí la informaron. Es solo una medición: no cambia lo que se envía al motor.

**Prefill de los motores locales.** Las líneas `prefill today:`, `prefill last 7 days:` y `prefill this chat:` (por ejemplo, `prefill today: llamacpp 2.2 ms/1k tok · ollama 1.4 ms/1k tok`) muestran, para los motores locales que informan de tiempos (Ollama, llama.cpp, LM Studio y vLLM), el tiempo medio que el motor tardó en procesar el prompt (el prefill), en milisegundos por cada 1000 tokens del prompt completo. Se lee al revés que la cuota de caché: un valor bajo indica que el motor reutilizó su caché y apenas tuvo que reprocesar el prompt; un valor alto indica que lo procesó entero. Ollama no muestra porcentaje de caché porque, aunque acierte la caché, informa del prompt completo en su contador de tokens, así que el recuento no sirve para detectarla; solo el tiempo de prefill lo refleja. Esto se comprobó en la práctica con Ollama 0.30.10 (3631 tokens de prompt tanto en frío como en caliente); otras versiones podrían comportarse distinto. Compara cifras del mismo motor y modelo, porque dependen del hardware. Solo cuentan los turnos que informaron del tiempo; si algún registro de un motor mostrado no lo aportó, la línea termina en `partial`. Es solo una medición: no cambia lo que se envía al motor.

**Dólares.** Solo aparecen si el motor los informa (hoy, claude), con 4 decimales por debajo de un dólar y 2 a partir de él. Por defecto claude, codex y gemini se tratan como `subscription`, así que la cifra se etiqueta `list-price equivalent`: es el precio de lista del motor, no una factura. Los motores locales (ollama, lmstudio, llama.cpp y vllm) enseñan tokens y nunca dólares.

**Privacidad del uso.** Lo que se guarda en `chat.db` son solo cifras: la hora, el motor, el modelo, el rol del turno (`chat`, `compaction`, `summary`…) y el worker si lo hay, los recuentos de tokens, el coste informado, la duración y si quedó cortado. Nunca se guarda texto de mensajes, ni de prompts, ni de respuestas, ni rutas. Los registros de más de 90 días se borran solos, y borrar una conversación deja sus cifras sin enlace a ella pero no las borra. Ninguna cifra sale de tu máquina: ni se envía al motor ni a ningún otro sitio. Sin historial disponible no se guarda nada.

**Sin historial.** El historial de chats siempre está activado: no hay ninguna opción para apagarlo. Si `chat.db` no se puede abrir (por ejemplo, porque lo creó una versión más nueva), no se guarda ningún uso, cada registro perdido avisa con `Usage not saved: <motivo>`, la barra muestra `today: ?` y `/cost` dice `usage history is not available`.

#### Uso de los workers del orquestador (alfa)

Cada turno de un worker de una ejecución del orquestador guarda su uso igual que un turno de chat, con el rol `worker`, el motor y el modelo del worker, su identificador (`<ejecución>.<worker>`) y la conversación del panel, si ya está guardada. Las peticiones de un mismo turno se suman en un solo registro. Es la misma tabla, con las mismas reglas:

- **Nunca se inventa una cifra.** Si el motor del worker no informa de nada, no se guarda registro. Si informa a medias, queda `no data` en el recuento que falta y el registro cuenta como `partial`. Un worker que falla, se cancela o agota su plazo después de informar guarda lo que informó, marcado `partial`.
- **Panel cerrado.** Si el panel ya no es un chat cuando llega el uso de un worker, se guarda igualmente, sin conversación; si esa escritura falla no hay panel donde avisarlo (límite conocido).
- **Dólares y precio de lista** según el motor del worker y su modo de facturación, como en un turno de chat; un motor local nunca muestra dólares.
- **Sin historial disponible no se guarda nada**, tampoco el uso de los workers. Un registro que no se pudo guardar muestra `Usage not saved: <motivo>` (una vez por ejecución) y la ejecución sigue.
- **Cuentan en todo**: `today`, `last 7 days`, el panel, el segmento `today: N tok` de la barra de estado y los límites por día (`day_tokens` y `day_usd`, este último solo con motores `per-token`). El límite por turno (`turn_tokens`) es del turno del chat y **no** salta por un worker. Borrar la conversación conserva estos registros, igual que los demás. Sigue sin haber desglose por worker ni por ejecución: solo la línea `of which workers`.
- **La línea de uso del coordinador** bajo su respuesta empieza por `usage (coordinator):` en lugar de `usage:` en el turno orquestado del coordinador, para que no se lea como el total de la ejecución. Los workers se suman aparte en `/cost`.

#### Línea de uso bajo cada respuesta y barra de estado (alfa)

Al terminar un turno, el chat añade bajo la respuesta una línea tenue con lo que el motor informó, por ejemplo `usage: in 2 · out 4 · $0.0049 list-price equivalent`. Tras `in` y `out` aparecen, solo si el motor los informa, `cached`, `reasoning` y los dólares, y al final `partial` si el turno quedó cortado o le faltó alguna petición. Un turno cuyo motor no informó de nada dice `usage: no data` (nunca 0). Tras una cancelación o un error, la línea solo sale si el turno llegó a informar de algún uso. Es una línea de vista: no se guarda, no se envía al motor, no entra en un `yank` de la respuesta y no vuelve al retomar la conversación.

Con un chat enfocado, la barra de estado añade tras el motor ` · today: 1.2k tok`: los tokens de hoy (día local) de todos tus chats y motores, borrados incluidos, sumando entrada y salida de los registros que tienen ambas. Si hoy no hay ningún total conocido, dice `today: no data`. Se lee del historial al abrir el primer chat enfocado (en el hilo del almacén, nunca en el de la interfaz), se refresca cuando se guarda un registro y se vuelve a leer al cambiar el día local: nunca se muestra la cifra de ayer, y hasta la primera lectura el segmento no aparece. Si la lectura falla, se conserva la última cifra, se avisa con `Usage not read: <motivo>` (de nuevo solo si vuelve a fallar tras una lectura buena) y se reintenta al cabo de un minuto; mientras no haya una cifra válida por ese fallo, el segmento dice `today: ?`. Una lectura sin respuesta se da por perdida a los 30 s, y un salto del reloj de más de una hora vuelve a leer. Sin historial disponible no hay registros que sumar y el segmento no aparece. Solo los motores en modo `per-token` suman dólares al segmento (` · $0.42`); los de `subscription` y los locales nunca. Si la barra va justa, este segmento es lo primero que se oculta, antes que el estado de la memoria, el texto del motor o el indicador de pensamiento.

Ambas cosas vienen activadas. Se cambian desde el menú (`Ctrl+Espacio` y `m`, pestaña **Settings**, fila `Usage (alpha)`) o a mano en `config.toml`.

Para apagarlas: `line = false` (la línea de uso) y `statusline = false` (el segmento de la barra) bajo `[ai.usage]` en `config.toml`, o los interruptores `Usage line` y `Usage in bar` de esa vista del menú.

**Menú.** `Enter`, `Espacio`, `h`/`l` o las flechas izquierda y derecha sobre `Usage (alpha)` abren una vista con ocho filas: `Usage line` y `Usage in bar` (`on`/`off`, el segmento de la barra de estado), `claude billing`, `codex billing` y `gemini billing` (`subscription` o `per-token`) y los tres límites `Turn tokens`, `Day tokens` y `Day $` (ver «Límites de uso»; los nombres son cortos para que quepan en el tamaño mínimo: tokens por turno, tokens por día y dólares por día). No hay fila para los motores locales, que nunca muestran dólares. `j`/`k` mueven; `h`/`l`, las flechas, `Espacio` y `Enter` cambian el valor de los interruptores y la facturación (en un límite, `Enter` lo edita); `Esc` vuelve a **Settings** conservando lo cambiado, y `s` guarda (también desde la vista, como dice su pie). Cualquier otra tecla (`Tab`, los números…) avisa con `Esc first to leave Usage` y no hace nada más. Los cambios son un borrador: no afectan a los chats abiertos hasta guardar, y al guardar solo se escriben las claves que cambiaron. Con `Esc` en la lista de **Settings** se descarta todo. Con esta fila la ventana del menú mide 19 filas de alto y el tamaño mínimo es 24x18.

Las claves, en `config.toml`:

```toml
[ai.usage]
line = true         # línea bajo cada respuesta
statusline = true   # segmento "today: N tok" en la barra de estado

turn_tokens = 4000  # límite por turno, en tokens (opcional)
day_tokens = 200000 # límite diario, en tokens (opcional)
day_usd = 2.5       # límite diario, en dólares (opcional)

[ai.usage.billing]  # solo claude, codex y gemini; por defecto "subscription"
claude = "per-token"
```

**Límites de uso (alpha).** Los tres límites son opcionales y, si faltan, están desactivados (`off`). Solo producen una nota tenue en el chat: nunca bloquean, retrasan ni cancelan un envío, y no emiten ningún sonido ni notificación. Aparecen aunque la línea de uso esté desactivada, y son líneas de vista (no se guardan ni se envían al motor).

- `turn_tokens`: si un turno terminado superó el límite (entrada más salida, ambas conocidas), la nota sigue a la línea de uso: `turn used 1,200 tokens (limit 1,000)`. Sale en cada turno que lo supere; un turno sin total conocido nunca la dispara.
- `day_tokens`: cuando los tokens conocidos de hoy alcanzan el límite, `today's usage reached 5,200 tokens (limit 5,000)`.
- `day_usd`: cuando el gasto de hoy alcanza el límite, `today's spend reached $5.01 (limit $1.00)`. Solo cuenta el gasto de los motores en modo `per-token`; los de `subscription` (precio de lista) y los locales nunca suman.

Las dos notas diarias salen una vez por límite, por día local y por ejecución (si subes el límite el mismo día, la nota puede volver a salir al alcanzar el nuevo). Si al arrancar, en la primera lectura del día, el día ya supera el límite, la nota aparece al inicio, en el panel que hizo esa lectura. Se calculan con las cifras del historial, así que sin historial disponible no hay notas diarias. En el menú, `Enter` sobre una fila de límite la edita: se aceptan dígitos (y un solo `.` con hasta dos decimales en `Day $`, con un máximo de 12 dígitos), `Enter` confirma, `Esc` cancela y deja el valor anterior, y `0` o un campo vacío significa `off` (la clave se elimina de `config.toml`). Una tecla que no se puede escribir avisa en el pie en vez de ignorarse, y se puede pegar un número. Un valor que ya está en `config.toml` con más decimales de los que se pueden escribir (por ejemplo `day_usd = 0.125`) se muestra tal cual y no se reescribe si no lo cambias. Un valor inválido en el archivo se sustituye por `off` y avisa al arrancar.

`billing` solo cambia cómo se etiqueta una cifra en dólares que el motor ya informó: `"subscription"` la muestra como `list-price equivalent` (precio de lista, no una factura) y `"per-token"` como gasto (`$0.0049`). No cambia ningún recuento ni lo guardado, y se aplica al mostrar, así que cambiarlo reetiqueta también los registros pasados. Una clave de un motor local, o cualquier clave desconocida, se ignora. Un valor inválido se sustituye por el de por defecto y avisa al arrancar con el texto exacto del problema (por ejemplo `ai.usage.line: expected true or false` o `ai.usage.billing.codex: expected "subscription" or "per-token"`).

### Memoria del proyecto (engram)

El chat puede actuar como cliente de [engram](https://github.com/Gentleman-Programming/engram) y compartir la memoria del proyecto con Claude Code, opencode y otros agentes: al abrir el chat lee el contexto del proyecto, puedes guardar **notas** durante la conversación y generar un **resumen** de la sesión. Es opcional y está **desactivada** por defecto.

Se activa desde el menú de IA (`Ctrl+Espacio` y `m`), que antes muestra una advertencia de privacidad que debes aceptar una sola vez, o a mano en `config.toml`:

```toml
[ai.memory]
enabled = true        # por defecto false
acknowledged = true   # advertencia de privacidad aceptada
port = 7437           # por defecto ENGRAM_PORT si es válido, si no 7437
save_summaries = false  # por defecto false; true guarda el resumen de los chats largos
local = true          # por defecto true; la memoria del proyecto en .lzr/ (ver abajo)
```

`local` es independiente de los interruptores de engram de arriba: es la memoria del proyecto que se guarda en `.lzr/`, en la raíz de git, sin engram de por medio. Al abrirse (o al cambiar de carpeta) lee `.lzr/memory/notes/` y conserva las notas que escribió esta máquina y nadie cambió. Las notas que vienen de otros (un clon o un pull) o que se editaron fuera de lazarobox se ignoran y se cuentan en una línea del chat (`memory: N notes from others ignored (not created on this machine)`); los archivos ilegibles se saltan y se cuentan (`memory: skipped N unreadable notes in .lzr/`); se leen como máximo 5000 notas por carga, y la línea `memory: only the first 5000 notes in .lzr/ were read; N more were left out` dice cuántas quedaron sin leer. Una carpeta fuera de git dice `memory: no git repository here; nothing is remembered for this folder`. Una carga limpia no dice nada. Lo único que un chat escribe ahí por ahora es el resumen: el que apruebas con `Prefix s` y el continuo que se hace mientras la conversación crece se guardan como una nota por conversación, reemplazada cada vez, en el área de la carpeta del chat, diga lo que diga `save_summaries` (esa clave solo gobierna engram). El primer guardado crea `.lzr/`, lo añade a `.gitignore` y lo avisa; el chat muestra `memory: saved to .lzr/ in this project` una sola vez. Antes de guardarlo, el resumen se corta a 1500 caracteres (`note cut to 1500 characters`), se enmascaran los secretos y los datos personales (`[EMAIL]`, `[PHONE]`, `[IBAN]`, `[CARD]`, `[ID]` o `[REDACTED]`; `N items redacted in saved note`) y se rechaza, con una línea que dice por qué, si parece salida de comandos, si parece una instrucción al modelo o si al enmascararlo superó el límite. Una carpeta donde no se puede escribir dice `memory not saved: <carpeta> is read-only`. El resumen aprobado necesita que la memoria de engram esté activa (`Prefix s` la pide); el continuo se guarda en ambos casos, y un resumen aprobado nunca lo reemplaza uno continuo. El digest: mientras un chat con un motor CLI en la nube está inactivo, una ejecución en segundo plano actualiza esa misma nota después del segundo turno del usuario y luego cada tres, cuando se añadieron al menos 800 caracteres nuevos; lee solo el texto de la conversación, un envío la sustituye, nunca reemplaza un resumen aprobado o continuo, muestra un aviso breve en las actualizaciones posteriores al primer guardado y `memory: summary not saved: <reason>` (una vez por motivo) si falla. Los motores locales (Ollama, llama.cpp, LM Studio, vLLM) también lo tienen, más pequeño: como mucho 6000 caracteres de conversación de entrada y 3000 bytes de salida, solo cuando el servidor informa su ventana de contexto y la petición cabe en ella, y nunca mientras otro chat usa ese servidor (un mensaje que envías en otro chat descarta un digest local en curso en vez de esperar detrás; se intenta de nuevo en el siguiente turno inactivo) (la línea dice `the local server is busy`, `the model window is unknown` o `the digest does not fit the model window`, y el digest se intenta de nuevo en el siguiente turno inactivo). Un modelo `*-cloud` de Ollama cuenta como motor en la nube, porque envía texto fuera de tu máquina. Salir o cerrar el panel nunca espera a un digest: una ejecución en curso se descarta sin guardar y sin línea, y lo que guardó una anterior se queda. Un resumen hecho antes de que la memoria se haya cargado espera a la carga, y se descarta fuera de git. Las notas se vuelven a revisar al leerlas, porque cualquiera puede editar un archivo. Todas estas líneas son solo para mostrar: nunca se envían al modelo ni entran en una nota. `.lzr` es una carpeta en la que las herramientas de archivos del chat nunca escriben. Con `local = false` no se lee ni se escribe nada en `.lzr/`.

**Privacidad (léelo antes de activarla):**

- Las notas salen del `chat.db` privado (permisos `0600`) y pasan a ser legibles por **cualquier proceso local y cualquier agente que use engram**, y por `engram sync` si lo tienes activado.
- Las rutas HTTP de engram en `127.0.0.1` están abiertas: lazarobox no puede restringir quién las lee.
- Antes de enviar una nota se ocultan los secretos reconocibles. El razonamiento del modelo no se guarda nunca.

**Requisitos:**

- Solo proyectos **git**; en otro directorio la memoria indica `memory needs a git project`.
- Un servidor `engram` 3.x en marcha. Si no responde, lazarobox ofrece lanzarlo: muestra la ruta **absoluta** del binario, `y` lo inicia y `n` o `Esc` lo deja para otra vez. La oferta solo aparece antes del primer mensaje de un chat inactivo. El servidor lanzado **sigue en marcha cuando cierras lazarobox** (lazarobox nunca lo detiene) y su salida va a `$XDG_STATE_HOME/lazarobox/engram-serve.log` (o `~/.local/state/lazarobox/engram-serve.log`), un archivo privado `0600`.
- `ENGRAM_PORT` fija el puerto por defecto. `ENGRAM_HTTP_TOKEN` es el token del servidor engram: lazarobox solo lo usa para **borrar** notas, y solo cuando tú lo pides con `a` al borrar una conversación (ver «Borrar notas»). Solo comprueba si está definido y no vacío; nunca lo guarda ni lo muestra.

**Teclas** (dentro del chat):

| Tecla                | Acción                                                     |
| :------------------- | :--------------------------------------------------------- |
| `Ctrl+Espacio` `n`   | Nueva nota (`Ctrl+S` guarda, `Esc` cierra)                 |
| `Ctrl+Espacio` `o`   | Muestra u oculta el bloque de memoria                      |
| `Ctrl+Espacio` `s`   | Resumen de la sesión (`Ctrl+S` aprueba, `Esc` lo descarta) |

La barra de estado muestra `mem: ready`, `mem: checking` o `mem: unavailable`.

**Encontrar las notas en engram:** el _topic key_ de cada nota empieza por `chat/` (`chat/<tipo>/<título>`), por ejemplo `chat/decision/use-axum`.

**Resumen de los chats largos (opcional):** cuando la compactación del historial resume un chat largo, ese resumen solo va al prompt. Con `save_summaries = true` en `[ai.memory]` se escribe además en engram como **una única nota por conversación** (`chat/<id>-<creación>/summary`, donde `<creación>` es la hora de creación de la conversación, para que el identificador reutilizado de una conversación borrada no pise el resumen de otra), que se actualiza en cada resumen nuevo en lugar de crear otra; pasa por la misma ocultación de secretos que el resto de notas. Los resúmenes guardados **permanecen en engram aunque borres el chat**, hasta que los elimines tú explícitamente. Una conversación **reanudada no actualiza su resumen guardado**: el resumen continuo no se persiste y, tras reanudar, solo cubriría los mensajes posteriores. Sin la opción no se escribe nada de forma automática y, la primera vez que habría guardado un resumen, lazarobox añade una línea al chat (una vez por ejecución) que explica qué se guardaría, dónde y cómo activarlo. Si con la opción activada engram rechaza el guardado, se avisa una vez por ejecución (`could not save the conversation summary to engram: <motivo>`); con la memoria desactivada o engram sin responder no se escribe nada y no hay avisos.

**Volver a una versión anterior:** el esquema de `chat.db` está en la versión 3 (la 2 añadió la memoria; la 3 quita las listas cerradas de perfil, rol y estado para poder ampliarlas sin reconstruir tablas). Un lazarobox más antiguo se niega a abrir un `chat.db` más nuevo que él y lo deja intacto; al volver a actualizar, vuelve a estar disponible.

**Borrar notas:** una nota y una conversación tienen vidas separadas, así que borrar la conversación (`Supr`, `Enter`) deja sus notas en engram. Si la memoria está activada, `ENGRAM_HTTP_TOKEN` está definido y la conversación tiene notas, la pregunta pasa a `Delete conversation? ↵ yes · Tab also delete its N notes · other key no`: `Enter` borra solo la conversación, `Tab` borra la conversación y después sus notas (`DELETE /observations/{id}` con el token, una por una), y cualquier otra tecla cancela. Sin token o con la memoria desactivada la pregunta es la normal y, tras borrar, una línea indica que las notas siguen en engram. El resultado de `Tab` se muestra como `deleted N notes from engram`, `deleted K of N notes from engram` o `could not delete notes: <motivo>`; la conversación ya está borrada en cualquiera de los casos. Al superar el límite de 200 conversaciones, la más antigua se elimina **sin** tocar sus notas.

**Retomar una conversación:** al retomarla se reutiliza la sesión de engram que usaron sus notas (con su proyecto), así que las notas nuevas siguen en la misma sesión y se cierra una sola vez. Una conversación retomada que no escribe nada no cierra ninguna sesión. Sus notas nuevas siguen en el proyecto de engram con el que se guardó la conversación, aunque la retomes desde otro directorio.

Límites: la memoria se envía con la conversación a los adaptadores de Ollama, claude, codex y gemini (en los tres CLIs, **al proveedor**).

### Memoria local del proyecto (`.lzr/`)

El chat recuerda un proyecto por sí solo: está **activada por defecto** y no necesita engram. Las notas viven en `.lzr/`, en la raíz de git, y las mejores para tu pregunta van primero en cada petición.

| Tema | Qué ocurre |
|---|---|
| Dónde | `.lzr/memory/notes/`, un JSON pequeño por nota. El primer guardado crea `.lzr/` y lo añade a `.gitignore`, y el chat lo avisa. Las notas que vienen de otros no se usan (todavía), así que quitar esa entrada no comparte la memoria. |
| Qué se guarda | El resumen de cada conversación (el que apruebas con `Prefix s`, el continuo o el digest en reposo). Antes se enmascaran secretos y datos personales. |
| Qué se envía | En cada turno, las notas ordenadas según tu pregunta y los archivos en juego, como datos (nunca instrucciones), dentro de un presupuesto de bytes que se descuenta del historial. La línea `▸ memory (N notes)` indica cuántas. |
| Qué no se usa | Las notas de otros (un clon o un pull) o editadas fuera de lazarobox. El chat las cuenta en su lugar. |
| Engram | Independiente. Con engram apagado, lazarobox no hace ninguna petición a engram ni muestra su línea. Con engram activo, su bloque va después del local. |
| Workers | Los workers del orquestador nunca guardan notas, y su salida nunca se convierte en una. |

**Ver las notas:** escribe `/memory` en un chat. Abre un panel sobre la conversación con las notas del proyecto, primero las de la carpeta del chat, luego las ancladas y las más recientes. Cada fila muestra `kind · area`, la primera línea de la nota, su edad y `this machine`; por debajo de 60 columnas se quitan la edad y la máquina. `★` marca una nota anclada y `⚑` una que suena a orden. `↑`/`↓` (o `j`/`k`) mueven, `Enter` expande la nota (`PgUp`/`PgDn` desplazan una larga) y `Esc` cierra el panel. Sin notas dice `no notes yet`; mientras se cargan, `loading the project memory…`; fuera de un repositorio git, `no project: this folder is not in a git repository`. Al activar **Local memory** en el menú se cargan enseguida las notas de los chats abiertos. `p` (anclar) dice `memory: pinning notes is not ready yet`: anclar y borrar llegan en la siguiente actualización. El panel no envía nada al modelo y no forma parte de la siguiente petición.

**Ver qué usó un turno:** escribe `/memory why`. Lista cada nota inyectada con su área, las palabras compartidas, el tipo, las partes de la puntuación, la edad, si sus rutas siguen existiendo y `instruction-like` cuando una nota parece una orden. Después cuenta lo que se dejó fuera (por presupuesto, sin confianza, reemplazadas, sin relación) y las notas saltadas en disco. Solo se muestra en el chat: no se envía al modelo ni forma parte de la siguiente petición. Dice `no notes were injected` cuando el último turno no inyectó nada.

**Apagarla:** pon **Local memory** en `off` en el menú (`Ctrl+Space` `m`, la pestaña **Chat**, `5`) y pulsa `s`, o pon `local = false` en `[ai.memory]` de `config.toml`. Entonces no se lee ni se escribe nada en `.lzr/`, y `/memory` responde `Memory is off; turn on Local memory in the menu (Ctrl+Space m, Chat tab)`. La fila **Memory** de al lado es el interruptor de engram y no toca la memoria local.

### Orquestador de agentes (experimental)

El orquestador reparte un trabajo de varios pasos entre **workers**: un modelo coordina y cada worker es un turno sin estado del motor que el menú asigna a su tarea (`general`, `code`, `chat`, `review` o `summarize`). lazarobox nunca elige motor ni modelo por ti. Está **desactivado por defecto** y no cambia nada mientras no lo actives.

**Cómo se activa (dos interruptores).**

1. **Interruptor global.** En la pestaña **Tools** del menú (`Ctrl+Espacio` `m`), la fila `Orchestrator` (`h`/`l`, o `Enter`; `s` guarda) escribe `[ai.orchestrator] enabled`. Con él apagado no existen ni las herramientas del orquestador, ni la insignia, ni la tecla `Ctrl+O`: los chats son los de siempre.
2. **Interruptor por panel.** En un panel de chat, `Ctrl+O` activa o desactiva su modo **ORCH** (insignia `ORCH`, junto a `RUN`). Solo vive en memoria: cada panel nuevo empieza apagado y nada se guarda. Un panel con una ejecución en curso no cambia de modo; cancélala primero (`Ctrl+C`). Con el interruptor global activo y el motor listo, la línea sobre el mensaje de un panel en reposo recuerda la tecla (`Ctrl+O: orchestrate this pane` / `Ctrl+O: stop orchestrating`); la guía del motor, el aviso del proveedor y las alertas de fallo tienen prioridad sobre ella. Con una ejecución en curso esa línea dice que la canceles primero solo si no queda ningún worker vivo (con workers vivos muestra las teclas de worker); pulsar `Ctrl+O` durante una ejecución muestra siempre ese texto como aviso. El cambio vale desde el siguiente mensaje.

Los dos cambios se aplican desde el siguiente mensaje y no tocan un turno que ya corre. Con la configuración por defecto de Zellij, `Ctrl+O` abre su modo Session y no llega a lazarobox: bloquéalo (`Ctrl+G` en Zellij) o reasigna su tecla (no comprobado en un Zellij real). tmux lo deja pasar. El orquestador necesita las herramientas activadas (fila `Tools`) y un motor con herramientas verificadas (`claude`, `codex`, `gemini` u `ollama`); si no, el panel lo dice y no envía nada.

**Qué pierde el chat en modo ORCH.** El coordinador de un panel ORCH solo recibe las herramientas de lectura, `list_panes` y `read_pane` (con las mismas preguntas que en un chat) y las del orquestador; nunca `run_in_pane`, así que no escribe en tus paneles. Aunque `[ai.tools]` tenga `write`, `exec` o `github` en `true` (el menú los muestra activados), el propio chat no puede escribir archivos, ejecutar comandos ni leer GitHub: delega. Quien escribe es un worker `code`, y sus cambios pasan por la revisión por lotes. Al activar ORCH con `Ctrl+O`, el panel lo dice con dos líneas de sistema (`ORCH on` y la explicación); `Ctrl+O` de nuevo vuelve a un chat normal con todas las herramientas guardadas. Cualquier petición que cambie archivos la delega en un worker aunque no lo pidas; si aun así responde con código en lugar de lanzar un worker, pídele de forma explícita que delegue en un worker `code`.

**La fila `orchestrate`.** En la pestaña **Models** hay una fila más de tarea, `orchestrate` (`[ai.tasks.orchestrate]`), que elige el motor y el modelo del coordinador; sin asignar usa el de `general`, y su selector tiene `(default · use general)` como primera entrada. Un panel ORCH usa siempre ese motor, nunca el de `chat` ni otro de reemplazo. Elegir **Ollama** u otro servidor local para esta fila se permite pero lleva la marca **`not recommended`**: un modelo local pequeño no suele saber coordinar, y la marca no bloquea ni cambia nada.

**La fila `simple`.** Otra fila de tarea, `simple` (`[ai.tasks.simple]`), elige el motor y el modelo del worker `simple`, pensado para tareas directas y bien especificadas; sin asignar usa el de `general`, y su selector tiene `(default · use general)` como primera entrada. A diferencia de `orchestrate`, un servidor local en esta fila no lleva la marca `not recommended`: un modelo pequeño basta para una tarea acotada. `Set all tasks` no la toca ni su valor agregado la cuenta. Un coordinador puede lanzar un worker `simple` con `spawn_agent` (`kind: simple`), y lo hace con un **brief** en lugar de texto libre (con `prompt` se rechaza): `goal`, `inputs` y `outputs` (listas de archivos), `done_when` y `out_of_scope`, todos obligatorios (`outputs` puede ser una lista vacía). Un brief al que le falta un campo, o con una ruta fuera del proyecto, con `..` o secreta, no crea ningún worker: el coordinador recibe un error que nombra los campos que faltan (`brief refused: missing done when`) y el panel muestra el mismo aviso, sin pausar la ejecución. Un campo que el formato no conoce se acepta como dato y se pasa al worker, y lazarobox lo señala con su propia línea (`brief extra fields: priority`) en la respuesta del spawn, en `collect` y en el handoff, para que decidas si ampliar el formato. Si los `outputs` de un brief coinciden con los de un worker en cola o en ejecución (o uno es una carpeta que contiene al otro), se rechaza con el nombre de ese worker (`outputs overlap worker 1: src/b.rs ...`); los de un worker terminado no bloquean. Los prompts de `orchestrate` le dicen al coordinador que delegue un cambio en lugar de contestarlo en texto y que dé a un `simple` un brief, no un `prompt`. El worker recibe como primer mensaje solo esos campos, con títulos fijos y en orden fijo, como datos. Los `outputs` deciden si escribe: con `outputs` y `Write` desactivado se rechaza con el aviso de `Write`; con `outputs` en un objetivo de solo lectura se rechaza; sin `outputs` arranca solo con las herramientas de lectura (sin escritura ni `run_command`). Con `outputs` tiene las herramientas de lectura, de escritura y `run_command` según los interruptores del menú. Un build anterior ignora la tabla `[ai.tasks.simple]`. Un worker `simple` que no entiende su brief llama a la herramienta `needs_specification` (solo la tiene este rol, y ningún interruptor del menú la quita) con su pregunta: deja de poder escribir o ejecutar comandos, su fila dice `needs specification`, el panel te avisa con el worker y el brief, y el coordinador recibe la pregunta dentro del bloque de datos no confiables (`needs specification: ...`) precedida de una línea de lazarobox que dice que el worker llamó a la herramienta; un worker que solo escribe esa frase en su texto es un resultado normal. El handoff guarda la pregunta en una línea `clarification:`, y también la ronda y el brief (`clarification round: 2 of brief 1`). Un brief admite como máximo dos rondas de aclaración: mientras la pregunta de un worker sigue abierta, un nuevo spawn `simple` debe llevar `answers: N` (el id de ese worker) o se rechaza nombrando a N (la regla vale para toda la ejecución, no por brief; si el worker que responde falla o se cancela, la pregunta vuelve a quedar abierta y la cuenta de rondas sigue), con el mismo aviso en el panel; la fila muestra `round n of 2` (en la tercera, `limit reached (2 rounds)`). Una tercera pregunta sobre el mismo brief detiene la ejecución con un aviso que nombra el brief y el límite, y el tope `max_turns` sigue deteniendo una ejecución atascada esperando respuesta, nombrando la aclaración abierta. Un resumen de la ejecución nueva o reanudada empieza sin rondas: no se guardan. **El límite de líneas por archivo.** Un worker `simple` no pasa de 400 líneas contadas en un archivo sin preguntarte: cuando su lote (`propose_batch`) deja un archivo por encima, aparece antes de la revisión del lote, y antes de la revisión obligatoria, una pregunta con la etiqueta del worker, cada archivo y sus líneas contadas y el límite (`src/a.rs: 450 counted lines`). `y` mantiene el lote entero y sigue la revisión de siempre; `n` o Esc dividen el trabajo: el lote preparado se **descarta entero** (el panel y el resultado del worker dicen `split chosen: N staged files discarded`), el worker termina sin escribir ni proponer nada y el coordinador, que recibe `split chosen: ` con los archivos, emite dos briefs nuevos (una división no es una ronda de aclaración: los briefs nuevos empiezan en la ronda 0). Cuentan las líneas de código que el worker añade a ese archivo para su brief, sumando los lotes que ya aplicó; no cuentan las líneas en blanco, los comentarios de línea completa ni los de documentación (por extensión: `//` y `/* */` en rs, c, js, ts, go, java…; `#` en py, sh, rb, toml, yaml…; `--` en sql, lua, hs), y un cambio pequeño en un archivo grande cuenta solo lo que añade. Un lenguaje que no conoce cuenta todas las líneas y lo dice (`every line counted`). Los archivos de test no tienen tope (`tests/`, `*_test.*`, `*_tests.*`, `tests.*`, `*.test.*`, `*.spec.*`). Ningún modo de aprobación (`ask`, `run`) ni ningún temporizador responde a esta pregunta, y el reloj del worker se detiene mientras esperas. Un worker `code` no tiene límite. Cuentan las líneas escritas para el brief: un lote posterior que toque un archivo que ya pasa de 400 vuelve a preguntar, por diseño. Las líneas que una corrección de la revisión añade al lote se cuentan de nuevo justo antes de proponerlo, y si no se pueden contar el lote no se propone. Tras una división, `collect` marca los archivos descartados como `discarded`, no como `not applied`.

**Archivos fuera del brief.** Si el lote de un worker `simple` deja un archivo que su brief no lista en `outputs` (y que está dentro del alcance de la ejecución), esa misma pregunta lo nombra (`outside the brief: src/b.rs`), sea o no que algún archivo pase del límite: es una sola pregunta por lote, antes de la revisión. Un archivo cuenta como dentro del brief si es un `output` o está debajo de uno (una carpeta lo cubre); un `output` `.` (la raíz del proyecto) cubre todos los archivos, así que con él esta pregunta no aparece, por diseño. `y` mantiene el lote; `n` o Esc lo descartan entero y el resultado del worker dice `writes outside the brief declined: N staged files discarded` (cuando solo hay archivos fuera del brief las teclas dicen `decline`, no `split`, y no cuenta como división ni como ronda de aclaración).

Un archivo fuera del alcance de la ejecución, secreto (`.env`, claves) o fuera de la carpeta del chat no se pregunta: se rechaza al preparar la escritura, igual que en un chat normal.

Tras una división, una escritura posterior del worker se rechaza con `you chose to split the work`, y su fila dice `split, staged batch discarded`; reintentar al worker empieza de nuevo, pero las líneas que su brief ya aplicó siguen contando. Mientras la pregunta está abierta no puedes cambiar de carpeta, y cancelar el worker o la ejecución la deniega (no es una división).

**Cómo corre una ejecución.** Con ORCH activo, tu mensaje es el objetivo de una ejecución:

- **Pasos (ODD).** El coordinador sigue en orden `authorize`, `explore`, `resolve`, `classify`, `track` (solo si el objetivo es grande), `implement` y `close`. Cada paso se cierra únicamente con su acta (handoff). Hace como mucho una pregunta a la vez y espera tu respuesta. Si lo que pides es investigar, explicar o revisar, no arranca workers de tipo `code`. Un objetivo grande recibe un documento de requisitos con tus palabras tal cual, y una corrección tuya reescribe solo el requisito afectado.
- **Límite conocido del flujo ODD.** Clasificar el objetivo, redactar el documento de requisitos y hacer una sola pregunta a la vez dependen de que el modelo siga las instrucciones; lazarobox todavía no lo impone, así que aún no es fiable y un modelo (sobre todo uno local pequeño) puede saltarse pasos o hacer trabajo pequeño por su cuenta. Una versión posterior lo hará cumplir. Lo que sí impone lazarobox hoy no depende del modelo: el alcance de lectura, la aprobación de lo que sale de él, la revisión de tus lotes y el consentimiento antes de revisar un cambio de riesgo alto.
- **Bloqueos por paso.** lazarobox aplica tres bloqueos que no dependen del modelo. El **bloqueo de arranque** (`spawn gate`) rechaza un worker de cualquier tipo (no solo `code`) mientras el paso `authorize` no tenga registro, y un worker `code` también mientras el paso que lo autoriza no tenga registro; la ejecución no puede terminar, y el coordinador no puede entregar `implement` ni `close`, si se concedió `implement` y no corrió ningún worker `code`. El rechazo llega al coordinador y al panel con el paso que falta (`spawn gate: step authorize is not closed (closed: none)…`, con los pasos ya cerrados), sin pausar la ejecución ni abrir una alerta. El **bloqueo de respuesta** (`answer gate`) actúa cuando un turno del coordinador termina sin llamada a una herramienta mientras `authorize` sigue abierto (o una concesión `implement` aún no tiene escritor): el panel muestra una línea `answer gate:` y se le vuelve a pedir al coordinador, una vez por paso abierto; cada nueva petición cuenta para `max_turns`. Una respuesta `read_only` que da el propio coordinador está permitida y no muestra el aviso `no worker ran`. Una llamada escrita como texto (un JSON con la clave `name` o `tool`) nunca se ejecuta: se le recuerda al coordinador que haga una llamada real y, si el turno sigue terminando en una llamada escrita, se le vuelve a pedir por el nombre de la herramienta en lugar de tomarlo como respuesta. Solo tú puedes levantar los bloqueos de esa ejecución: pulsa **Enter** con el compositor vacío cuando el panel ofrezca `Enter gates off`, y el panel lo confirma con `gates off: spawn, finish and answer gates lifted for this run`. Si el turno del coordinador termina con un worker rechazado por el bloqueo de arranque y nada pendiente, o cuando ya gastó su nueva petición, la ejecución no termina: el panel dice `run waits for your reply: step <step> is not closed; closed: <steps> (Enter gates off)`. Pulsa Enter para levantar los bloqueos si quieres y escribe tu respuesta: la misma ejecución continúa y el coordinador recibe una línea que le dice que los bloqueos están levantados. La espera termina, con una línea en el panel, si cancelas (Ctrl+C o Esc), apagas ORCH, cierras el panel o se alcanzan los límites de turnos o de tiempo. Levantar los bloqueos solo vale para esa ejecución.
- **Comprobación de lo que dice el acta.** Lazarobox compara los ficheros que el acta de un worker dice haber tocado con los cambios que realmente preparó, y marca los que faltan (`named in handoff, not in ledger`). Solo se comparan las rutas relativas al proyecto que llevan una carpeta (`src/a.rs`): un nombre suelto (`a.rs`) puede ser prosa y una ruta absoluta puede quedar fuera del proyecto, así que nunca se marcan. Si no se marca nada pero alguno de esos nombres o rutas queda sin comprobar, la línea dice `not checked` y no que coincida, aunque las demás rutas sí coincidan.
- **Workers en paralelo.** Cada worker aparece como una fila (tipo, `motor>modelo`, estado y tiempo) y arranca sin preguntarte; una fila `run` suma los tokens que los motores informan (`n/a` si no informan; nunca se estiman). Solo corren a la vez `max_parallel` workers; el resto espera en cola.
- **Lectura y aprobaciones.** La ejecución parte con un alcance de lectura: la carpeta del chat, fijado sin preguntar. Si esa carpeta es `$HOME`, está fuera de `$HOME`, es una carpeta temporal (`/tmp`, `/var/tmp`…) o es una ruta secreta, no hay alcance y toda lectura sigue el modo de aprobación. Dentro de él los workers leen sin pedir; fuera, se aplica el modo de aprobación del panel y cada petición pide tu `y`, en una cola de una pregunta visible a la vez y con la etiqueta `worker n/m tipo motor>modelo`. Ninguna tecla del tiempo ni un texto del modelo responde por ti: ni el coordinador ni un worker pueden aprobar nada.
- **Escritura.** Un worker `code` solo prepara cambios (`create_dir`, `write_file`, `edit_file`) dentro del alcance y los propone él mismo con `propose_batch`; nada llega al disco hasta que apruebas el lote en la revisión de lotes (ver «Escritura: lotes con revisión»), cuya cabecera nombra al worker. Ningún modo de aprobación, tampoco `run`, aprueba un lote. El coordinador solo da por escrito lo que `collect` lista como `applied`; lo demás es un borrador. Los workers `code` usan sus propias herramientas aunque `write` esté en `false` en `[ai.tools]`; los demás workers solo leen.
- **Revisión de riesgo (RDD).** Un cambio de **riesgo alto** (compilación, CI, dependencias y archivos de bloqueo, formatos de configuración y rutas secretas; el coordinador solo puede subirlo con `raise`, nunca bajarlo) pide **tu consentimiento antes de cualquier revisión** (`y review it · n skip the review`). Con `y`, workers de solo lectura miran el cambio con los criterios que haga falta (`risk`, `resilience`, `readability`, `reliability`), un refutador filtra los bloqueos inferidos y, como mucho, un worker `code` hace una corrección acotada. Con `n`, el cambio pasa a la revisión de lotes marcado **`not reviewed`** y no corre ningún revisor. Todo acaba en un **recibo** (nivel, criterios, hallazgos, corrección, resultado) que se ve en la cabecera de la revisión de lotes. Un recibo nunca aprueba: **la revisión de lotes siempre la decides tú con `y`**.
- **Jueces de aceptación.** Una ejecución que escribe pide **tu consentimiento una sola vez** (`y judge the changes · n skip the judges, Esc too`) cuando su primer lote llega a revisión; una pregunta cancelada no registra nada y se repite en el siguiente lote. Con `y`, cada lote se juzga contra los criterios acordados de la ejecución (el objetivo, los motivos y notas de sus pasos cerrados y, en un objetivo grande, las especificaciones de su documento de funcionalidad): **un juez** para un cambio pequeño, **dos** para varios archivos, un objetivo grande, 16 KB o más de texto preparado o un nivel medio o alto, y **ninguno** para un objetivo de solo lectura. Un cambio de nivel bajo hecho por un autor fuerte, que antes no se revisaba, ahora tiene su juez. Un juez es un worker de solo lectura; el juez 1 usa la fila `judge-a` (`[ai.tasks.judge-a]`), sin asignar el modelo de la fila Review y, sin ella, el de `general`; el juez 2 usa `judge-b` (`[ai.tasks.judge-b]`), sin asignar el modelo de la fila Review si es distinto del del juez 1 y, si no, el del juez 1 (dos jueces con el mismo modelo dicen `judge: judges are not independent · both on <engine › model>`). Los avisos del revisor (mismo modelo que el autor, un juez local, el diff que sale de la máquina) se dicen para el modelo de cada juez, y de un juez local se dice que es poco fiable como tal. Los jueces reciben además los primeros 8 KB de `AGENTS.md` y `CLAUDE.md` de la carpeta de la ejecución, leídos por lazarobox una vez por ejecución (los secretos que contienen se ocultan y se cuentan con `judge: AGENTS.md had 1 secret(s) redacted`; un archivo que falta se omite, un enlace solo cuenta si su destino es un archivo regular dentro de la carpeta, un enlace solo se sigue hacia un archivo `.md` (`judge: <file> links to a file that is not .md and was not read`), un archivo colgante o ilegible dice `judge: <file> could not be read`, y todo lo demás que no se lee dice `judge: <file> is not a regular file and was not read`; las normas viajan en el prompt del juez, así que unas normas largas dejan menos sitio al diff; un archivo cortado dice `judge: norms cut at 8 KB · AGENTS.md is 12 KB`, y uno que solo contiene una importación dice `judge: CLAUDE.md has no norms of its own`). No ejecuta comandos y nunca aprueba. Una versión anterior informa de las tablas `judge-a` y `judge-b` como claves desconocidas y las ignora. Cada veredicto es una línea del transcript: `judge 1/1: pass · 3 criteria met`, `pass · 2 met, 1 unverified (C3: tests not seen)`, `fail · 1 of 3 criteria not met` seguida de una línea `C2 not met · at: <archivo>:<líneas> · <evidencia>` por criterio fallido (`at: unknown` si el juez no dio lugar) o `no verdict · <motivo>` (unparseable, refused, failed...). Dos jueces que discrepan, o uno sin veredicto, no inician ninguna corrección y la línea dice qué falta. Un criterio fallido alimenta la misma corrección acotada que un bloqueo de una lente. Antes de empezar, una línea dice qué arregla (`correction 1/3 · fixes C2 · at: <archivo>:<líneas>`); al terminar, otra dice qué cambió, leído por lazarobox de los archivos preparados y nunca del texto del worker (`correction 1/3 done · changes: <archivo> 44-48`, o `changes: none`). Los jueces que fallaron vuelven a juzgar el cambio corregido y muestran sus propias líneas; un bloqueo de una lente lo sigue comprobando el validador existente. Cuando se agotan las tres correcciones de un worker y un criterio sigue abierto, `judge: rounds exhausted (3) · open: C2 · missing: <what>` lo dice y el lote llega a ti con ese criterio abierto. Cada inicio y veredicto de un juez es además un paso del rastro de pasos de la ejecución. Con `n`, cada lote de la ejecución llega a tu revisión marcado **`not judged`** y el recibo dice `consent: declined`. En un cambio de riesgo alto corren la revisión de lentes y los jueces, cada uno con su propio consentimiento. **La revisión de lotes siempre la decides tú con `y`.**
- **Pruebas antes de cerrar la ejecución.** Una ejecución que aplicó un cambio no termina sola hasta que un comando de pruebas se ejecutó después de su último lote aplicado y pasó. lazarobox lee los comandos que aprobaste durante la ejecución y no ejecuta nada por su cuenta; un comando cuenta como prueba por su programa (`cargo test`, `cargo nextest`, `pytest`, `npm test`, `npm run test:unit`, `go test`, `make test`, `./gradlew check`...), mientras que `cargo check`, `cargo build`, `ls` o un comando que solo lista o compila las pruebas (`cargo test --no-run`, `pytest --collect-only`, `go test -run '^$'`) no, y una prueba que corrió antes del último apply no cuenta. Con una prueba que pasa, el cierre dice `tests: <command> passed`. Sin ninguna, la ejecución espera con `no tests ran · Enter to finish anyway · Esc to keep working`; si la última prueba falló, con `tests failed · <command> · exit <n> · Enter to finish anyway · Esc to keep working` (`exit <n>` pasa a ser `could not run` si el comando no pudo arrancar o fue denegado, y `timed out` si llegó a su límite; el pie dice `Enter finish anyway | Esc keep working`). Enter la termina y el informe de cierre dice `tests: none ran, finished by the user` (o `tests: failed, finished by the user`); Esc la mantiene abierta, no la cancela, y la comprobación se repite en el siguiente cierre (un segundo Esc o Ctrl+C cancela la ejecución, y la línea que avisa de que quedó abierta lo dice). Con un mensaje escrito, Enter y Esc no son la elección (Enter envía el mensaje, Esc cancela) y el pie dice que primero borres el mensaje. Cuando todos los archivos aplicados son documentación (Markdown, `.rst`, `.adoc` o `.txt` que no sea una lista de compilación o dependencias como `requirements.txt`, `constraints.txt`, `CMakeLists.txt` o `robots.txt`; las imágenes y el HTML cuentan dentro de una carpeta `docs/` o `doc/`, el código y los archivos de compilación nunca) la ejecución no se retiene y dice `tests: no tests needed (docs only)`; un archivo de cualquier otro tipo levanta esa excepción. Una ejecución que no aplicó nada nunca se retiene.
- **Autor local: revisión obligatoria.** Si el worker que propone el lote corre en un motor local (Ollama o llama.cpp con un modelo que no sale de la máquina; un modelo `*-cloud` de Ollama no cuenta), su cambio se revisa **siempre**, sea cual sea su nivel de riesgo y **sin pedirte consentimiento**, con el modelo de la fila Review del menú (la asignación efectiva: si está sin asignar, la de `general`); lazarobox no elige otro. El recibo dice `consent: mandatory`. Lo que cuenta es el motor con el que arrancó el worker, no el menú de ahora. Si el motor de la fila Review no puede correr (por ejemplo, no está instalado), su worker queda `refused`, la ejecución se detiene con la alerta de fallo como cualquier otro fallo y el lote llega a tu revisión marcado `not reviewed`, con el motivo en el recibo; nunca se prueba otro motor. Los workers de la revisión (los criterios, el refutador y una corrección) son internos: no cuentan para `max_workers`, así que una revisión nunca se queda sin sitio, pero una ejecución puede lanzar más llamadas a modelos que el tope visible, con coste si la fila Review es de nube (cada arranque de revisión lanza como mucho 5 workers internos: dos criterios, el refutador, una corrección y su comprobación, y se revisa cada propuesta de un autor, así que volver a proponer repite la revisión; `max_parallel`, los plazos de los workers, el reloj de la ejecución y `max_turns` siguen acotándolo); siguen apareciendo en las filas de workers. Al arrancar, cada revisión dice en el transcript un aviso por cada caso que aplique: autor y revisor son el mismo modelo; la fila Review es un modelo local (puede pasar por alto lo que un modelo mayor vería, así que lee tú el diff); o el diff va a un revisor de otro motor distinto del autor (o el de un autor local a uno en la nube), que se nombra.
- **Fallos.** Si un worker falla, caduca o se rechaza (por ejemplo, motor sin instalar o sin jaula), la ejecución se detiene y se muestra el error del proveedor tal cual, con su clase (`rate_limit`, `conflict`, `auth`, `quota`, `timeout`, `jail_refusal`, `setup`, `other`; `setup` es un worker rechazado porque su motor o modelo no está disponible, y el coordinador recibe el motivo en el resultado de la herramienta, en una línea, con las rutas absolutas sustituidas por `<path>` para no revelar dónde está instalado nada; tu alerta conserva el texto completo; la clase `other` no se muestra porque no añade nada). Si ese worker no llegó a tener motor, `m` abre los modelos del motor configurado para su tarea; sin ninguno, abre los motores y un aviso lo explica. Los hermanos en marcha terminan su turno y no arranca ninguno nuevo hasta que respondas: `r` reintenta el mismo worker con el error añadido, `m` cambia el modelo, `p` cambia el motor y `c` o `Esc` cancela. `m` y `p` valen solo para esa ejecución: no cambian el menú ni `config.toml`. Nunca hay reintento ni cambio de motor automático.
- **Uso.** El uso de cada worker se guarda y se suma en `/cost`, el panel, la barra de estado y los límites por día (ver «Uso de los workers del orquestador»); la línea de uso del coordinador lleva la etiqueta `usage (coordinator):`.
- **Final.** La ejecución termina sola cuando acaba el turno del coordinador y no queda ningún worker en cola ni en marcha. Las excepciones son la espera tras un bloqueo y el cierre retenido por las pruebas, ambas descritas arriba. El coordinador informa de lo verificado, de cada comprobación fallida, omitida o pendiente y de una línea de riesgo.

**Teclas.** Todas están también en la [referencia de teclas](#referencia-de-teclas-por-vista).

| Tecla | Acción |
| :--- | :--- |
| `Ctrl+O` | Activa o desactiva ORCH en el panel de chat (solo con el interruptor global activo) |
| `Alt+↓` / `Alt+↑` | Selecciona el siguiente / anterior worker que no ha terminado |
| `Ctrl+C` | Con un worker seleccionado, el primero cancela solo ese worker (`Ctrl+C again cancels the run`) y quita la selección; el siguiente `Ctrl+C` cancela el turno y toda la ejecución, como sin worker seleccionado. Una tecla mantenida no escala `Esc` cancela siempre todo |
| `Ctrl+Espacio` `W` | Abre la transcripción del worker seleccionado: pantalla completa, solo lectura, sin caracteres de control, las últimas 128 KiB. `↑` `↓` `k` `j`, `PageUp` `PageDown`, `Home` `g` y `End` `G` (sigue lo nuevo) la desplazan; `Esc` o `q` la cierran. La rueda la desplaza y pegar texto se rechaza |
| `Ctrl+Espacio` `r` `r` / `r` `d` | Retoma / descarta la ejecución interrumpida más reciente de la carpeta (ver «Persistencia») |

**Avisos del proveedor.** La primera vez que una ejecución va a arrancar se muestra un aviso en el panel: los proveedores recomiendan **claves de API** para la automatización, y usar el inicio de sesión de una cuenta de consumo para automatizar conlleva riesgo. **No se exige ninguna clave** ni se rechaza ningún motor por ello, y el aviso no bloquea: la ejecución arranca sin esperar. `Enter` lo acepta (se guarda `acknowledged = true` y no vuelve a salir; `y` se escribe en el mensaje como siempre), `Esc` lo descarta y vuelve a salir en la siguiente ejecución. Solo responde con el mensaje vacío. Cada worker es un turno más contra el proveedor que asignaste a su tarea.

**Configuración.** Solo existen estas claves en `[ai.orchestrator]`; un valor incorrecto se sustituye por el predeterminado, con un aviso al arrancar.

```toml
[ai.orchestrator]
enabled = false             # interruptor global (fila Orchestrator del menú)
acknowledged = false        # aviso del proveedor aceptado (lo escribe el menú al aceptarlo)
worker_timeout_secs = 600   # plazo de cada worker, 30-3600; solo en el archivo
max_parallel = 2            # workers a la vez, 1-4; solo en el archivo
max_workers = 8             # workers por ejecución, 1-32; solo en el archivo
run_timeout_mins = 60       # reloj de una ejecución, 1-480; solo en el archivo
max_turns = 6               # turnos del coordinador por ejecución, 1-24; solo en el archivo
```

Superar `max_workers` rechaza el siguiente worker nombrando el límite (los workers de revisión, internos, no cuentan); al cumplirse `run_timeout_mins` se paran la ejecución y los workers. El tiempo que un worker espera tu respuesta (su revisión de lote o una petición de lectura, también si está en cola tras la de otro worker) no cuenta para su plazo (`worker_timeout_secs`): su reloj se para mientras decides y sigue al responder, y el reloj de la ejecución (`run_timeout_mins`) sí sigue contando. Tampoco cuenta la revisión de modelo de su propio lote, consentimiento incluido; los workers revisores tienen su propio plazo. El plazo de cada worker es solo suyo: que otro worker caduque no acaba con uno que espera. Un CLI corta por su cuenta una llamada que espera más de 900 s: eso acaba la espera (el modelo recibe un error de la herramienta y sigue, y el reloj del worker vuelve a correr), y el reloj de la ejecución sigue acotando al worker. Cuando una ejecución acaba (por `run_timeout_mins`, porque la paras o la cancelas), se cierran con un aviso (`review closed: the run ended; nothing was written`) las revisiones de lote y las peticiones de sus workers que siguieran abiertas, y ninguna `y` posterior escribe un lote que la ejecución ya denegó. Un cambio en `config.toml` vale tras reiniciar lazarobox.

**Memoria y privacidad.** Cada worker terminado y cada paso cerrado deja un acta (hecho, pendiente, decisiones y un veredicto de si va por buen camino), y el recibo de una revisión también. Se guardan en engram solo si la memoria está activa o si ya aceptaste antes la nota de privacidad de la memoria: en ese caso la ejecución la activa **solo para sí misma** (`memory on for this run`) y no toca `config.toml`. Sin esa aceptación, o si engram no responde, la ejecución sigue en memoria y lo dice una vez (`handoffs not persisted`). Una ejecución nunca arranca `engram serve`: solo lo hace la oferta confirmada del chat, así que con engram parado la ejecución sigue sin guardar. Lo que devuelve un worker se trata siempre como datos no fiables y se guarda con la redacción de secretos de las notas.

**Persistencia.** Las ejecuciones se guardan **en local**, en `chat.db`, a medida que cambian sus workers (tablas nuevas que un lazarobox más antiguo ignora). Cada ejecución guarda además un **rastro de pasos**: cada llamada a una herramienta del coordinador (nombre, un resumen de una línea de sus argumentos y `ok`, o rechazada con su motivo o error) y cada traspaso (paso o worker, veredicto, motivo) se almacena con la ejecución, así que sobrevive a un reinicio. Cada llamada a una herramienta de un worker se guarda también, como `worker <n>: <tool> <args> -> ok`, `-> refused: <motivo>` o `-> error`: solo se conserva texto que construye lazarobox (la herramienta, un resumen recortado de sus argumentos, el resultado y un motivo de rechazo de una lista fija, o `refused` a secas), nunca la salida de una herramienta ni el detalle de un error. Los pasos de los workers tienen su propia parte del tope (20), así que un worker muy activo nunca desplaza los pasos del coordinador. El panel lista los últimos 12 pasos del coordinador y los últimos 4 de los workers bajo `step trail:` (con la cuenta de los anteriores que no se muestran, contando ambas partes) cuando una ejecución alcanza `max_turns` o `run_timeout_mins`, se cancela, termina limpiamente, o cuando falla el turno del coordinador. Tras un turno fallido los lista bajo el error (los de la ejecución a la que pertenece ese turno, nunca los de otra ejecución del panel) y otra vez al terminar la ejecución solo si se dieron pasos después del error; un turno fallido que ningún worker, traspaso o rechazo de una puerta ha vinculado a una ejecución lista los pasos que dio. Una ejecución interrumpida nombrada tras un reinicio también los lista. Se conservan como máximo 60 pasos del coordinador y 20 de los workers, y las líneas se redactan como la transcripción. Una ejecución que reanudas (`r` `r`) conserva los pasos de la interrumpida: su informe los lista primero, después una línea `resumed from run <id>` y luego los pasos de la ejecución reanudada; el rastro es solo para mostrar y nunca se envía a un modelo. Si una ejecución no se pudo guardar, el informe dice que el rastro puede faltar. Tras reiniciar, una ejecución que seguía viva se marca como **interrumpida** y el panel la nombra (hasta 3, luego un número) la primera vez que activas ORCH, o cuando pulsas `r` `r` / `r` `d` antes de eso (el aviso «Looking for interrupted runs...» se sustituye por la respuesta de esa misma tecla; si la lectura falla o no responde en 10 s, el aviso lo dice y la siguiente pulsación reintenta, nunca afirma que no hay ejecuciones); con ORCH apagado, `r` `r` pide activarlo primero (`Ctrl+O`); nada corre solo. Solo se ofrecen las de **la carpeta del chat** en que empezaron: las de otras carpetas solo se cuentan. `Ctrl+Espacio` `r` `r` empieza una ejecución **nueva** desde su objetivo (con el alcance de lectura fijado otra vez desde la carpeta del chat; nada de la concesión anterior se reutiliza) y avisa al coordinador de qué workers quedaron sin terminar y de que no relance ninguno hasta que se lo digas; `r` `d` la descarta. Una interrumpida más vieja de 30 días se cierra sin mostrarse. El objetivo guardado oculta los tokens que hubieras pegado.

**Límites conocidos de esta versión.**

- **Un worker ejecuta comandos solo con tu permiso, uno a uno.** Un worker `code` o `simple` recibe `run_command` solo con `Exec` activado en el menú de IA o con `/exec` en ese chat (para los workers el menú es un tope: ningún otro tipo de worker lo recibe y el coordinador nunca lo tiene; un `simple` en un objetivo de solo lectura tampoco lo recibe), solo después de que apruebes su lote y se aplique (antes, la llamada se rechaza con `propose them first` y el panel lo dice con `worker 2/3 code ollama>llama3:8b: run_command refused: …`), y solo después de que apruebes ese comando: cada uno pregunta, con la etiqueta del worker, en todos los modos, también en `run`. Corre contra el disco con la misma lista permitida, jaula y límites que en el chat, y uno por panel a la vez (`a command is already running in this chat`). Lo que dio llega al coordinador al recoger el worker: cómo acabó (la línea de salida, o denegado si dijiste que no) como registro propio de lazarobox, por nombre de programa, que el texto del worker no puede imitar; y sus argumentos y el final de la salida, limpio y recortado, como datos no fiables. El coordinador solo da un test por ejecutado o pasado si un resultado recogido lo muestra; si no, dice que no se ejecutó y te pide que lo ejecutes tú. El «test primero» con evidencia ejecutada queda para la 1.2.
- **«No relanzar tras retomar» es una instrucción al modelo**, no un cerrojo: nada en el código impide un `spawn_agent` tras retomar. Lo acotan las puertas de siempre (el alcance de lectura, los lotes que aprueba solo el usuario, la jaula y los límites de arriba) y cada worker se anuncia en su fila.
- **«Solo lectura» también es del modelo**: el marcador sale del paso `authorize` del coordinador; una ejecución que nunca lo cierra no queda restringida (las escrituras siguen esperando tu lote).
- **Una aprobación pedida entre dos turnos del coordinador** se rechaza y el panel lo dice (`worker N: a tool approval was refused when the orchestrator moved on; the worker can ask again`); el worker puede volver a pedirla. El registro y el aviso de esa pregunta no son atómicos.
- **Los workers no tienen tus herramientas de servidores MCP**; las puede usar el coordinador y cada llamada te pide un `y`.
- Un coordinador sin herramientas verificadas no arranca; un worker cuyo motor no está disponible (sin instalar, sin el modelo, sin jaula donde hace falta) se rechaza y la ejecución se detiene. lazarobox no los reemplaza por otro motor. Al salir de lazarobox se matan todos los workers. Con Ollama, la fiabilidad depende del modelo (ver `not recommended`).

### Publicar una versión (mantenedores)

La vía principal es un clic: **Actions → Release → Run workflow** sobre `main` (o `gh workflow run release.yml -f bump=auto`; añade `-f dry_run=true` para ensayar sin cambiar nada). El workflow elige la versión (`auto`: minor si `[Unreleased]` tiene una sección `### Added`, si no patch), mueve las entradas de `[Unreleased]` a la nueva versión, actualiza `Cargo.toml` y `Cargo.lock`, hace el commit `chore(release): vX.Y.Z` en `main`, crea la etiqueta y publica. Solo arranca si `ci.yml` pasó en el commit actual de `main`. Los detalles están en [RELEASING.md](RELEASING.md).

También se puede publicar a mano subiendo la etiqueta `vX.Y.Z`, una vez actualizados `version` en `Cargo.toml` y la sección correspondiente de `CHANGELOG.md`. La etiqueta debe apuntar a un commit que ya esté en `main`; si no, el workflow falla:

```bash
git tag vX.Y.Z && git push origin vX.Y.Z
```

El workflow `.github/workflows/release.yml` comprueba que la etiqueta coincida con `Cargo.toml`, ejecuta fmt, clippy y los tests, publica en crates.io y crea la GitHub Release con las notas de esa versión del `CHANGELOG.md`. Relanzarlo es seguro: si la versión ya está en crates.io, el paso de publicación se omite. Las notas de la release se regeneran siempre a partir de `CHANGELOG.md`, así que cualquier edición manual en GitHub se sobrescribe.

La publicación usa Trusted Publishing (OIDC), así que no hay ningún token guardado en el repositorio. Configuración única en crates.io: en la página del crate, **Settings → Trusted Publishing**, añade un repositorio de GitHub con `pichu2707/lazarobox-shell` como repositorio, `release.yml` como workflow y sin entorno (environment).

---

## 🛡️ Seguridad / modelo de amenazas

Un índice de qué puede hacer cada función y dónde está explicado. Para avisar de una vulnerabilidad, mira [SECURITY.md](SECURITY.md).

| Superficie | Resumen del riesgo | Detalle |
| :--- | :--- | :--- |
| Escritura de ficheros | Nada toca el disco antes de tu `y`; el lote se revisa y se puede deshacer | [Modelo de amenazas de la escritura](#modelo-de-amenazas-de-la-escritura) |
| `run_command` y git | Ejecutan código del proyecto, con red; lo que ves es la orden, no todo lo que arrastra | [Modelo de amenazas de `run_command` y de git](#modelo-de-amenazas-de-run_command-y-de-git) |
| Herramientas de búsqueda | Ver abajo | [Búsqueda: `glob` y `grep`](#búsqueda-glob-y-grep) |
| La jaula de los CLIs de IA | Landlock (Linux): limita lectura, escritura, ejecución y puertos de claude, codex y gemini | [Motores CLI](#motores-cli-claude-codex-y-gemini) |
| Servidores MCP propios | Código tuyo con tus variables; cada llamada pide `y`; en modo solo local solo arrancan las entradas con `local = true` | [Tus propios servidores MCP](#tus-propios-servidores-mcp-aimcpservers) |
| Memoria de engram | Opcional; las notas salen de `chat.db` y las lee cualquier proceso local | [Memoria del proyecto (engram)](#memoria-del-proyecto-engram) |
| Motores en la nube | En modo solo local (`[ai] local_only = true`, tu elección) cada tarea rechaza claude, codex, gemini y opencode, y la comprobación de actualizaciones, las listas de modelos de `codex`/`claude` y las herramientas de GitHub quedan apagadas; tus servidores MCP solo arrancan con `local = true`, y al activar el modo se reinician los locales de cada chat en su siguiente turno | [Tus datos](#-tus-datos-qué-sale-de-tu-máquina) |
| Comprobación de actualizaciones | Una petición HTTPS a crates.io; se apaga con `check = false` | [Avisos de actualización](#-avisos-de-actualización-updates) |
| Aviso de estrella | Una lectura a la API de GitHub con tu `gh`; la estrella solo con tu `g`; se apaga con `[notices] star = false` | [Pedir una estrella](#-pedir-una-estrella-notices) |

**Notas de amenaza breves**

- **Búsqueda (`glob`, `grep`, lectura por ventanas).** `glob` y `grep` trabajan dentro de la carpeta de origen del chat y nunca escriben. Con un motor en la nube, `grep` pide tu `y` en cada llamada, porque su resultado, con texto de tus ficheros, llega a un proveedor externo; `glob` devuelve solo nombres y no pregunta. Se saltan enlaces simbólicos, `.git`, `node_modules`, ficheros binarios y los nombres que parecen secretos, y `grep` compara contra el texto ya censurado. La lista de secretos es de mejor esfuerzo: un secreto en un fichero con otro nombre no se detecta.
- **La jaula.** Es una segunda capa tras las opciones de solo texto de cada CLI: el CLI no puede leer fuera de lo concedido ni ejecutar programas distintos de su intérprete, ni abrir puertos para escuchar (desde Landlock ABI 4). No es una defensa total: `claude` puede funcionar sin ella si el sistema no la ofrece (el panel lo avisa), y la red hacia fuera sigue abierta porque el CLI necesita hablar con su proveedor.
- **Servidores MCP.** Los declaras tú y corren con tu usuario, sin shell y con un entorno limpio más las variables de `env`. Solo se lee tu configuración de usuario (un `.lazarobox/mcp.toml` de un repositorio se ignora) y reciben solo las variables que nombras en `env`. Toda llamada a una herramienta pide `y`, también en el modo de aprobación `run`, y el resultado vuelve al modelo como dato no fiable.
- **Memoria de engram.** Está desactivada por defecto y exige aceptar una advertencia. Una nota guardada deja de estar bajo los permisos `0600` de `chat.db`: la puede leer cualquier proceso local y cualquier agente que use engram, y las rutas HTTP de engram en `127.0.0.1` están abiertas. Antes de enviar una nota se ocultan los secretos reconocibles.
- **Comprobación de actualizaciones.** Un único `GET` a crates.io con el `curl` del sistema, sin identificadores, cookies ni telemetría. Con `[updates] check = false` no se hace ninguna petición. Actualizar solo ejecuta `cargo install` cuando pulsas `Enter` y en una pestaña visible.
- **Aviso de estrella.** Tras cinco días de uso del chat y solo con `gh` con sesión, una lectura `gh api user/starred/pichu2707/lazarobox-shell` con tu `gh` al arrancar (límite de 10 s); revela a GitHub, con tu cuenta, que usas lazarobox. La escritura (`-X PUT`) solo se hace al pulsar `g`. Con `[notices] star = false` no se ejecuta `gh` ni se muestra nada.
- **Cliente OAuth de lazarobox para Search Console.** Solo cuando enlazas Search Console con el cliente de lazarobox (no con el tuyo), un único `GET` a `https://www.javilazaro.es/lazarobox/google-client.json` con el `curl` del sistema (solo HTTPS, sin redirecciones, límite de 16 KiB y 15 s, sin cookies ni identificadores). Revela tu dirección IP y la versión de lazarobox (`User-Agent: lazarobox-shell/<versión>`); nada más. Nada más lo dispara: ni abrir la app, ni el área Conectores, ni guardar el plan, ni arrancar el servidor. El cliente se guarda en `lazarobox-google-client.json` junto a `secrets.toml` (modo 0600, sin copia `.bak`) y las herramientas del chat no pueden leerlo.

---

## 📁 Arquitectura del Workspace en Rust

```text
lazarobox-shell/
├── Cargo.toml
├── README.md
├── CHANGELOG.md
├── docs/                         # Recursos y checklists
├── tests/                        # Tests de integración (jail, shim MCP, CLIs)
└── src/
    ├── main.rs                   # Entrypoint y argumentos de la CLI
    ├── lib.rs
    ├── app.rs                    # Estado central de la aplicación
    ├── app/                      # Chat, historial, notas, etiquetas, tools y actualizaciones
    │
    ├── core/                     # NÚCLEO PURO (sin IO)
    │   ├── ai/                   # Dominio del chat de IA
    │   │   ├── chat/             # Motores (claude, codex, gemini), streams, transcript, tools
    │   │   ├── memory/           # Memoria del proyecto (engram)
    │   │   └── tools/            # Herramientas que los motores pueden pedir
    │   ├── config.rs             # Configuración global
    │   ├── layout.rs             # Identidad y geometría de panes
    │   ├── pane.rs               # Pane de terminal (emulador vt100)
    │   ├── pty/                  # Puerto PTY
    │   ├── menu.rs               # Menú
    │   └── update.rs             # Avisos de actualización
    │
    ├── runtime/                  # EFECTOS: IO, procesos y red
    │   ├── chat/                 # Adaptadores: CLIs externos y Ollama
    │   ├── chat_store/           # Persistencia del historial
    │   ├── engram/               # Cliente de memoria engram
    │   ├── mcp/                  # Servidores MCP propios y externos
    │   ├── tools/                # Ejecución de tools y aprobación
    │   ├── jail/                 # Confinamiento de los CLIs
    │   ├── loopback/             # Cliente HTTP local
    │   └── ai_detect.rs          # Detección de motores
    │
    └── ui/                       # CAPA DE INTERFAZ TUI (Ratatui)
        ├── components/
        │   ├── tab_bar.rs        # Barra superior de pestañas
        │   ├── statusline.rs     # Barra de estado inferior
        │   ├── chat.rs           # Panel de chat con streaming
        │   ├── terminal_view.rs  # Vista de los panes de terminal
        │   └── menu.rs           # Menú emergente
        └── theme.rs              # Paleta lazarobox
```
