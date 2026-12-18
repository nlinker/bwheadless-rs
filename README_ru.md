# bwheadless на Rust — один EXE

<p>
  <a href="README.md">English</a> |
  <a href="README_ru.md">Русский</a>
</p>


Порт лаунчера для классической **StarCraft: Brood War 1.16.1 (Windows x86)**. Лаунчер переносит собственный образ в память запущенного им StarCraft. Код хуков входит в `bwheadless.exe`. Он загружает BWAPI и другие DLL, переданные через `-l`, а в headless-режиме запускает сетевой матч без интерфейса, звука и пользовательского ввода.

| Режим                          | Поведение                                                                                                                                        |
|--------------------------------|--------------------------------------------------------------------------------------------------------------------------------------------------|
| `--headful`                    | Обычный интерфейс StarCraft. Меню, карту, встроенного соперника и сохранение повторов можно настроить в BWAPI.                                   |
| Без флагов режима или `--join` | Ищет сетевой матч. С `--game NAME` ждёт лобби с этим именем.                                                                                     |
| `--host --map FILE`            | Создаёт сетевое melee-лобби. Матч запускается после подключения второго участника.                                                               |
| `--single --map FILE`          | Headless-одиночная melee-игра против встроенного AI: свободные слоты карты занимают компьютеры той же расы, матч стартует без второго участника. |

Порт рассчитан на оригинальную раскладку адресов исполняемого файла 1.16.1. Remastered, другие патчи и изменённые сборки `StarCraft.exe` вне заявленной совместимости.

## Сборка на Windows

Для сборки на Windows 10/11 понадобятся Rust 1.85 или новее, Visual Studio Build Tools с компонентом **Desktop development with C++** и Windows SDK. Из корня проекта выполните в PowerShell:

```powershell
rustup target add i686-pc-windows-msvc
cargo build --locked --release --target i686-pc-windows-msvc
```

Результат сборки — **`target/i686-pc-windows-msvc/release/bwheadless.exe`**. Для запуска достаточно этого EXE и установленной игры с теми DLL, которые передаются через `-l`. Лаунчер можно держать рядом со `StarCraft.exe` или передать путь к игре через `--exe`. Путь из `--exe` считается от текущей папки PowerShell. Рабочей папкой игры становится папка выбранного `StarCraft.exe`.

Кросс-сборка из Linux с 32-битным MinGW-w64:

```bash
rustup target add i686-pc-windows-gnu
CARGO_TARGET_I686_PC_WINDOWS_GNU_LINKER=i686-w64-mingw32-gcc \
  cargo build --locked --release --target i686-pc-windows-gnu
```

Результат кросс-сборки — `target/i686-pc-windows-gnu/release/bwheadless.exe`.

## BWAPI против встроенного AI

Из папки игры, если `bwheadless.exe` лежит там же:

```powershell
.\bwheadless.exe --headful -e StarCraft.exe -l bwapi-data/BWAPI.dll
```

Для автоматического старта задайте параметры в существующей секции `[auto_menu]` файла `bwapi-data/bwapi.ini`. Укажите путь к карте из вашей установки и при необходимости замените расу соперника:

```ini
[auto_menu]
auto_menu = SINGLE_PLAYER
map = maps/(2)Example.scx
race = Zerg
enemy_count = 1
enemy_race = Terran
save_replay = maps/replays/%MAP%_$Y$m$d_$H$M$S.rep
```

Сохраняет повтор BWAPI после завершения матча. Для бота, загружаемого в игру как DLL, укажите его в секции `[ai]`. Если бот работает как отдельный BWAPI-клиент, запустите клиент отдельно. Имена параметров можно сверить с шаблоном вашей версии BWAPI. [Шаблон bwapi.ini](https://github.com/bwapi/bwapi/blob/main/Release_Binary/Starcraft/bwapi-data/bwapi.ini)

Строка `searching for games to join...` при запуске без `--headful` означает, что лаунчер ждёт сетевое лобби. Для матча со встроенным AI без интерфейса используйте `--single`:

```powershell
.\bwheadless.exe --single -e StarCraft.exe -m "maps/(2)Example.scx" -r Z --dll bwapi-data/BWAPI.dll
```

## Headless-матч между двумя участниками

Откройте два PowerShell в папке игры. Для двух копий на одном ПК проверьте, что ваша версия BWAPI предоставляет сетевой режим Local PC (`SMEM`).

Хост:

```powershell
.\bwheadless.exe --host --localpc --name Host --game TestMatch --map "maps/(2)Example.scx" --race Z --dll bwapi-data/BWAPI.dll
```

Второй участник:

```powershell
.\bwheadless.exe --join --localpc --name Guest --game TestMatch --race T --dll bwapi-data/BWAPI.dll
```

Для LAN поставьте `--lan` в обеих командах. При прямом обмене UDP укажите соответствующий адрес второго ПК через `--lan-sendto IP`. Все ключи и сокращения выводит `.\bwheadless.exe --help`. Ключ `-l` можно повторять. `--installpath PATH` задаёт значение `InstallPath`, которое BWAPI использует при поиске конфигурации.

## Устройство проекта

| Файл                 | Назначение                                                                                 |
|----------------------|--------------------------------------------------------------------------------------------|
| `src/options.rs`     | Разбор аргументов лаунчера                                                                 |
| `src/launch.rs`      | Запуск StarCraft, размещение образа лаунчера и передача управления на стартовом потоке     |
| `src/image.rs`       | Размещение секций PE32, перенос абсолютных адресов и восстановление импортов               |
| `src/runtime.rs`     | Выделение памяти и вывод из скопированного кода через Win32                                |
| `src/game/engine.rs` | Сетевое лобби, загрузка матча и игровой цикл                                               |
| `src/game/hooks.rs`  | Перехваты функций Brood War, Storm, Winsock и обход блокирующего `ConnectNamedPipe` в Wine |
| `src/x86.rs`         | Перенос инструкций в x86-трамплины через `iced-x86`                                        |

Лаунчер читает собственный PE32, раскладывает секции так, как они должны лежать в памяти, и переносит абсолютные адреса на новую базу. На стартовом потоке StarCraft восстанавливаются импорты копии, затем запускается её функция установки хуков. После этого управление переходит обратно на оригинальный старт игры. Изменения делаются в памяти запущенного процесса. Файл `StarCraft.exe` на диске сохраняется в исходном виде.

Скопированный код использует Win32 для кучи, синхронизации и вывода. Это позволяет вызывать хуки без повторного запуска точки входа и инициализации CRT лаунчера. Копия образа остаётся в процессе до завершения матча. `BWAPI.dll` по-прежнему указывается через `-l`.

Команда `cargo test --locked` проверяет разбор аргументов, раскладку PE32, перенос адресов, восстановление импортов и x86-трамплины. Для проверки типов MSVC x86 используйте `cargo check --locked --all-targets --target i686-pc-windows-msvc`. Запуск с настоящими `StarCraft.exe` и `BWAPI.dll` в этой среде не проверен.

