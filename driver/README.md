# Sonvirel Virtual Microphone

Экспериментальный драйвер записи PortCls/WaveRT для Windows 10 версии 2004 и новее, x64. Ветка содержит исходники и сборку для проверки. Установка в обычную Windows требует подписи Microsoft. На этой стадии загрузка в ядро, совместимость с Discord и фактическая задержка не проверены.

## Сборка

Установите Visual Studio 2022 Build Tools с C++ x64, Windows SDK и WDK 10.0.26100.0 с KMDF 1.31. Запустите из корня репозитория в PowerShell.

```powershell
.\driver\build.ps1
cargo test --locked
cargo build --locked --release
```

Сценарий запускает тесты очереди из `tests.cpp`, компилирует драйвер, выполняет InfVerif и Inf2Cat. В `target\driver\package` появятся SYS, INF и CAT. В `target\driver\SonvirelMic.cab` также входит PDB. Не распространяйте CAB как пользовательский установщик. Он содержит отладочные данные.

## Подпись и установка

1. Для тестирования владелец учётной записи Windows Hardware Developer Program подписывает CAB сертификатом организации и отправляет его через Partner Center по [инструкции Microsoft](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-attestation). Для выпуска проверьте [требования к подписи](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/kernel-mode-code-signing-policy--windows-vista-and-later-). Сборка ничего не отправляет.
2. Распакуйте возвращённые Microsoft файлы в отдельную папку, например `C:\Signed\SonvirelMic`. Сохраняйте SYS, INF и CAT вместе. Для первого прогона используйте тестовый ПК с WDK.
3. Проверьте пакет, затем выполните установку из PowerShell с правами администратора. Установщик проверяет каталог и подписи до вызова DevCon. Он создаёт одно устройство `Root\SonvirelMic`. Не запускайте повторно для обновления.

```powershell
.\driver\install.ps1 -Package C:\Signed\SonvirelMic -VerifyOnly
.\driver\install.ps1 -Package C:\Signed\SonvirelMic
.\target\release\sonvirel.exe doctor
.\target\release\sonvirel.exe devices
```

При удалении закройте Sonvirel и приложения записи. В диспетчере устройств откройте «Звуковые, игровые и видеоустройства», проверьте ИД оборудования `ROOT\SONVIRELMIC` и удалите только это устройство.

## Проверка после установки

Закройте голосовые чаты и остановите Sonvirel. Первый тест выдаёт тихий тон только в виртуальный микрофон, затем проверяет тишину после очистки. Уровень записи Windows должен быть ненулевым.

```powershell
cargo test --locked signed_driver_delivers_pcm_then_silence -- --ignored --nocapture
.\target\release\sonvirel.exe run --mode filters
```

В другом окне выполните `sonvirel.exe probe --input "Sonvirel Virtual Microphone" --seconds 10 --period-ms 2` из каталога CLI. Проверьте команды `m` и `p`, возобновление записи, закрытие клиента, отключение физического микрофона и счётчики потерь. При нескольких микрофонах задайте физический вход по индексу из `devices`. Выберите Sonvirel Virtual Microphone в Discord.

Для замера задержки запишите физический и виртуальный входы на общую временную шкалу. Сравните сдвиг серии импульсов для `raw`, `filters` и `rnnoise`, медиану, p95 и число пропусков. Фиксируйте фактические периоды, загрузку и устройство. Это измерение заканчивается на виртуальном входе. Задержку кодека, сети и приёмника Discord измеряйте отдельно.

## Устройство

Движок передаёт моно PCM32 48 кГц через частное свойство KS на фильтре SonvirelTopology. Максимум 480 отсчётов за вызов. Согласуйте версию, коды команд и размеры в `fifo.h` и `src/audio/virtual_mic.rs`. При изменении ABI обновите версию в обеих реализациях.

Очередь на 4096 отсчётов работает только при открытой записи. Драйвер выдаёт нули при нехватке данных и сбрасывает очередь после 100 мс без записи. При смене состояния потока и явной очистке накопленные данные отбрасываются. Драйвер объявляет [минимальный период 2 мс](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio). Период выбирает клиент. Диспетчеризация таймера с шагом 1 мс повышает нагрузку во время записи.

Доступ к передаче получает один PID. Через секунду без обращения другой процесс может занять устройство. PID исключает конкурирующих отправителей, но не подтверждает подлинность приложения. Любой локальный процесс с соответствующим доступом к интерфейсу может занять свободный вход. До публичного выпуска требуется проверка прав доступа, устойчивости драйвера и совместимости на тестовом оборудовании.

## Происхождение

Код в `portcls/` и INF адаптированы из [Microsoft Windows Driver Samples, SimpleAudioSample](https://github.com/microsoft/Windows-driver-samples/tree/bc620750290b6bd463a8168ade5e54255ab9cac7/audio/simpleaudiosample). Copyright Microsoft Corporation. Исходники драйвера распространяются по [Microsoft Public License](LICENSE).
