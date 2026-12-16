
ARG BASE_IMAGE=unsloth/unsloth
FROM ${BASE_IMAGE}

ENV UNSLOTH_LLAMA_CPP_BACKEND=vulkan

RUN set -eux; \
    \
    echo "=== Configure Ubuntu mirror ==="; \
    test -f /etc/apt/sources.list.d/ubuntu.sources; \
    sed -i \
      -e 's|http://archive.ubuntu.com/ubuntu/|https://ftp.halifax.rwth-aachen.de/ubuntu/|g' \
      -e 's|http://security.ubuntu.com/ubuntu/|https://ftp.halifax.rwth-aachen.de/ubuntu/|g' \
      /etc/apt/sources.list.d/ubuntu.sources; \
    \
    echo "=== Disable NVIDIA CUDA APT repository ==="; \
    find /etc/apt/sources.list.d \
      -maxdepth 1 \
      -type f \
      \( -name '*.list' -o -name '*.sources' \) \
      -exec grep -l 'developer.download.nvidia.com/compute/cuda' {} \; \
      | while read -r file; do \
          echo "Disabling NVIDIA repository in $file"; \
          mv "$file" "$file.disabled"; \
        done; \
    \
    echo "=== Update package indexes ==="; \
    apt-get update; \
    \
    echo "=== Install Intel Vulkan runtime ==="; \
    apt-get install -y --no-install-recommends \
      mesa-vulkan-drivers \
      libvulkan1 \
      vulkan-tools; \
    \
    echo "=== Install pinned Vulkan llama.cpp prebuilt ==="; \
    SCRIPT=/opt/unsloth-studio-app/src/studio/install_llama_prebuilt.py; \
    test -f "$SCRIPT"; \
    python "$SCRIPT" \
      --install-dir /opt/unsloth/llama.cpp \
      --llama-tag b13171 \
      --published-release-tag b13171-mix-b01aa90 \
      --llama-backend vulkan; \
    \
    echo "=== Verify Vulkan installation ==="; \
    test -f /opt/unsloth/llama.cpp/build/bin/libggml-vulkan.so; \
    test -x /opt/unsloth/llama.cpp/build/bin/llama-server; \
    \
    echo "=== Clean package cache ==="; \
    apt-get clean; \
    rm -rf /var/lib/apt/lists/*
