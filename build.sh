#!/bin/bash

# Скрипт автоматической сборки sshbmlite для Unix/Linux платформ
# Автоматически определяет дистрибутив и ставит системные зависимости

TARGET=$1

if [ -z "$TARGET" ]; then
    TARGET="local"
fi

# Функция автоопределения дистрибутива и установки пакетов
install_dependencies() {
    if [ -f /etc/os-release ]; then
        . /etc/os-release
        echo "=== Проверка и установка системных зависимостей ==="
        
        case "$ID" in
            fedora|rhel|centos)
                echo "Обнаружена система из семейства Red Hat ($NAME). Ставим пакеты через dnf..."
                sudo dnf groupinstall -y "Development Tools"
                sudo dnf install -y musl-gcc mingw64-gcc mingw64-gcc-c++ perl make cmake pkg-config
                ;;
            ubuntu|debian|pop|mint)
                echo "Обнаружена система из семейства Debian ($NAME). Ставим пакеты через apt..."
                sudo apt update
                sudo apt install -y build-essential perl cmake pkg-config musl-tools gcc-mingw-w64
                ;;
            arch|manjaro)
                echo "Обнаружена система из семейства Arch ($NAME). Ставим пакеты через pacman..."
                sudo pacman -S --needed base-devel perl cmake pkgconf musl mingw-w64-gcc
                ;;
            *)
                echo "[Предупреждение] Неизвестный дистрибутив ($ID). Убедитесь, что у вас вручную установлены gcc, musl-gcc, mingw, perl и make."
                ;;
        esac
    else
        echo "[Предупреждение] Не удалось прочитать /etc/os-release. Скрипт попробует продолжить сборку напрямую."
    fi
}

echo "=== Запуск сборки sshbmlite ==="
echo "Целевая платформа: $TARGET"

# Вызываем установку зависимостей, если таргет требует кросс-компиляции или статики
if [ "$TARGET" != "local" ]; then
    install_dependencies
fi

case "$TARGET" in
    "local")
        echo "Сборка под текущую платформу..."
        cargo build --release
        ;;
    "linux_x64")
        echo "Сборка строго статичного бинарника под Linux x86_64 (musl)..."
        rustup target add x86_64-unknown-linux-musl 2>/dev/null
        cargo build --release --target x86_64-unknown-linux-musl
        ;;
    "win_x64")
        echo "Сборка под Windows x86_64 (mingw)..."
        rustup target add x86_64-pc-windows-gnu 2>/dev/null
        cargo build --release --target x86_64-pc-windows-gnu
        ;;
    "mac_arm64")
        echo "Сборка под macOS Apple Silicon (M1/M2/M3)..."
        rustup target add aarch64-apple-darwin 2>/dev/null
        cargo build --release --target aarch64-apple-darwin
        ;;
    "mac_x64")
        echo "Сборка под macOS Intel x86_64..."
        rustup target add x86_64-apple-darwin 2>/dev/null
        cargo build --release --target x86_64-apple-darwin
        ;;
    "all")
        echo "Сборка всех доступных кросс-платформенных целей..."
        
        echo "-> 1/4 Linux x64 static..."
        rustup target add x86_64-unknown-linux-musl 2>/dev/null
        cargo build --release --target x86_64-unknown-linux-musl
        
        echo "-> 2/4 Windows x64..."
        rustup target add x86_64-pc-windows-gnu 2>/dev/null
        cargo build --release --target x86_64-pc-windows-gnu

        if [[ "$OSTYPE" == "darwin"* ]]; then
            echo "-> 3/4 macOS Apple Silicon..."
            rustup target add aarch64-apple-darwin 2>/dev/null
            cargo build --release --target aarch64-apple-darwin
            
            echo "-> 4/4 macOS Intel..."
            rustup target add x86_64-apple-darwin 2>/dev/null
            cargo build --release --target x86_64-apple-darwin
        else
            echo "[Предупреждение] Сборка macOS таргетов пропущена (требуется хост macOS)"
        fi
        ;;
    *)
        echo "Ошибка: Неизвестная целевая платформа '$TARGET'"
        echo "Доступные варианты: local, linux_x64, win_x64, mac_arm64, mac_x64, all"
        exit 1
        ;;
esac

echo "=== Сборка успешно завершена! ==="