// Win64 ABI. Opaque handles, callback addresses and context pointers use pointer-sized words.
uint64_t CreateThread(uint64_t attributes, uint64_t stack_size, uint64_t entry, uint64_t context, uint32_t flags, uint64_t thread_id);
uint32_t WaitForSingleObject(uint64_t handle, uint32_t milliseconds);
int32_t CloseHandle(uint64_t handle);

void InitializeSRWLock(uint64_t *lock);
void AcquireSRWLockExclusive(uint64_t *lock);
void ReleaseSRWLockExclusive(uint64_t *lock);
uint32_t TlsAlloc(void);
int32_t TlsSetValue(uint32_t key, uint64_t value);
uint64_t TlsGetValue(uint32_t key);

void AcquireSRWLockShared(uint64_t *lock);
void ReleaseSRWLockShared(uint64_t *lock);
void Sleep(uint32_t milliseconds);
