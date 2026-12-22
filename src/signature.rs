//! Цифровий підпис exe (Authenticode): чи цілий файл, чи довіряє сертифікату Windows і хто підписав.
//!
//! Потрібно автооновленню. Контрольна сума лежить у тому самому релізі, що й exe, тож від підміни релізу вона не
//! рятує; підпис же зробити можна лише токеном. Кого вважати «своїм», у коді не записано: нова версія має бути
//! підписана тим самим, ким підписана копія, що зараз працює (`update::same_publisher`).

use std::path::Path;
use std::ptr::null_mut;

use layout_switcher::update::Publisher;
use windows_sys::Win32::Foundation::{
    CERT_E_REVOCATION_FAILURE, CRYPT_E_NO_REVOCATION_CHECK, CRYPT_E_REVOCATION_OFFLINE, INVALID_HANDLE_VALUE,
    CERT_E_CHAINING, TRUST_E_NOSIGNATURE,
};
use windows_sys::Win32::Security::Cryptography::{
    CertGetNameStringW, CERT_CONTEXT, CERT_NAME_ATTR_TYPE, CERT_TRUST_IS_EXPLICIT_DISTRUST,
    CERT_TRUST_IS_NOT_SIGNATURE_VALID, CERT_TRUST_IS_PARTIAL_CHAIN, CERT_TRUST_IS_REVOKED, CERT_TRUST_IS_UNTRUSTED_ROOT,
};
use windows_sys::Win32::Security::WinTrust::{
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
    WTD_DISABLE_MD2_MD4, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, WTD_REVOKE_NONE, WTD_REVOKE_WHOLECHAIN,
    WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};

use crate::win::wide;

const BROKEN_CHAIN: u32 = CERT_TRUST_IS_NOT_SIGNATURE_VALID
    | CERT_TRUST_IS_UNTRUSTED_ROOT
    | CERT_TRUST_IS_PARTIAL_CHAIN
    | CERT_TRUST_IS_REVOKED
    | CERT_TRUST_IS_EXPLICIT_DISTRUST;

/// Що Windows каже про підпис файлу.
pub(crate) enum Signature {
    /// Підпису нема взагалі (збірка власноруч або версія до 0.9.9).
    None,
    /// Файл цілий, сертифікату Windows довіряє.
    Valid(Publisher),
    /// Підпис є, але не годиться: файл змінено, сертифікат відкликано чи йому нема довіри. Код помилки Windows.
    Bad(i32),
}

/// Перевірити підпис файлу. `online` — питати ще й, чи не відкликано сертифікат (через мережу; якщо сервер
/// відкликань недоступний, перевіряємо без цього, щоб закритий порт не зупиняв оновлення).
pub(crate) fn check(path: &Path, online: bool) -> Signature {
    let r = unsafe { verify(path, online) };
    match r {
        Err(CERT_E_REVOCATION_FAILURE | CRYPT_E_REVOCATION_OFFLINE | CRYPT_E_NO_REVOCATION_CHECK) if online => {
            to_signature(unsafe { verify(path, false) })
        }
        r => to_signature(r),
    }
}

fn to_signature(r: Result<Publisher, i32>) -> Signature {
    match r {
        Ok(p) => Signature::Valid(p),
        Err(TRUST_E_NOSIGNATURE) => Signature::None,
        Err(code) => Signature::Bad(code),
    }
}

unsafe fn verify(path: &Path, online: bool) -> Result<Publisher, i32> {
    let name = wide(&path.to_string_lossy());
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: name.as_ptr(),
        hFile: null_mut(),
        pgKnownSubject: null_mut(),
    };
    let mut data: WINTRUST_DATA = std::mem::zeroed();
    data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    data.fdwRevocationChecks = if online { WTD_REVOKE_WHOLECHAIN } else { WTD_REVOKE_NONE };
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous = WINTRUST_DATA_0 { pFile: &mut file };
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    data.dwProvFlags = WTD_DISABLE_MD2_MD4 | if online { WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT } else { 0 };

    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let rc = WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, &mut data as *mut _ as *mut _);
    // Хто підписав — з того самого результату перевірки, а не окремим читанням файлу.
    let result = if rc == 0 { signer(&data).ok_or(CERT_E_CHAINING) } else { Err(rc) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, &mut data as *mut _ as *mut _);
    result
}

unsafe fn signer(data: &WINTRUST_DATA) -> Option<Publisher> {
    let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
    if prov.is_null() {
        return None;
    }
    let sgnr = WTHelperGetProvSignerFromChain(prov, 0, 0, 0);
    if sgnr.is_null() {
        return None;
    }
    // Другий запобіжник, крім коду WinVerifyTrust: ланцюжок сертифікатів має доходити до кореневого, якому довіряє
    // Windows. (Wine на обірваний ланцюжок відповідає «усе гаразд» — покладатися на сам код не варто.)
    let chain = (*sgnr).pChainContext;
    if chain.is_null() || (*chain).TrustStatus.dwErrorStatus & BROKEN_CHAIN != 0 {
        return None;
    }
    let cert = WTHelperGetProvCertFromChain(sgnr, 0);
    if cert.is_null() || (*cert).pCert.is_null() {
        return None;
    }
    let c = (*cert).pCert;
    Some(Publisher {
        country: attribute(c, c"2.5.4.6"),
        organization: attribute(c, c"2.5.4.10"),
        reg_no: attribute(c, c"2.5.4.5"),
    })
}

/// Поле власника сертифіката за OID (порожнє, якщо поля нема).
unsafe fn attribute(cert: *const CERT_CONTEXT, oid: &std::ffi::CStr) -> String {
    let len = CertGetNameStringW(cert, CERT_NAME_ATTR_TYPE, 0, oid.as_ptr() as *const _, null_mut(), 0);
    if len <= 1 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize];
    let n = CertGetNameStringW(cert, CERT_NAME_ATTR_TYPE, 0, oid.as_ptr() as *const _, buf.as_mut_ptr(), len);
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}
