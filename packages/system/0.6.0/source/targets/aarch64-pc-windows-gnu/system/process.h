int32_t MultiByteToWideChar(uint32_t cp, uint32_t flags, const int8_t *src, int32_t len, uint16_t *dst, int32_t cap);
int32_t WideCharToMultiByte(uint32_t cp, uint32_t flags, const uint16_t *src, int32_t len, int8_t *dst, int32_t cap, uint64_t fallback, uint64_t used);
uint32_t GetEnvironmentVariableW(const uint16_t *name, uint16_t *dst, uint32_t cap);
uint32_t GetModuleFileNameW(uint64_t module, uint16_t *dst, uint32_t cap);
uint32_t GetCurrentDirectoryW(uint32_t cap, uint16_t *dst);
void SetLastError(uint32_t error);
