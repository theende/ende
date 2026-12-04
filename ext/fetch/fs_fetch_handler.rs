// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::rc::Rc;

use ende_core::CancelFuture;
use ende_core::OpState;
use ende_core::futures::FutureExt;
use ende_core::url::Url;
use ende_fs::FileSystemRc;
use ende_fs::FsError;
use ende_fs::OpenOptions;
use ende_io::fs::FileResource;
use ende_permissions::CheckedPath;
use ende_permissions::OpenAccessKind;
use ende_permissions::PermissionsContainer;
use http_body_util::combinators::BoxBody;

use crate::CancelHandle;
use crate::CancelableResponseFuture;
use crate::FetchHandler;
use crate::ResourceToBodyAdapter;

/// An implementation which tries to read file URLs via `ende_fs::FileSystem`.
#[derive(Clone)]
pub struct FsFetchHandler;

impl FetchHandler for FsFetchHandler {
  fn fetch_file(
    &self,
    state: &mut OpState,
    url: &Url,
  ) -> (CancelableResponseFuture, Option<Rc<CancelHandle>>) {
    let cancel_handle = CancelHandle::new_rc();
    let path = match deno_path_util::url_to_file_path(url) {
      Ok(path) => path,
      Err(err) => {
        return (
          async move { Err(super::FetchError::UrlToFilePath(err)) }
            .or_cancel(&cancel_handle)
            .boxed_local(),
          Some(cancel_handle),
        );
      }
    };
    let fs = state.borrow::<FileSystemRc>().clone();
    let permissions = state.borrow::<PermissionsContainer>().clone();
    let path = permissions
      .check_open(Cow::Owned(path), OpenAccessKind::Read, Some("fetch()"))
      .map(CheckedPath::into_owned);
    let url_string = url.to_string();
    let response_fut = async move {
      let checked = path?;
      let file = match fs
        .clone()
        .open_async(checked.clone(), OpenOptions::read())
        .await
      {
        // (Ende only.) The path changed between check and open: check
        // where it led, and try once more there (see ende_fs::verified).
        Err(FsError::Moved(real)) => {
          let real = ende_fs::verified::recheck_moved(
            &permissions,
            real,
            &checked.as_checked_path(),
            OpenAccessKind::Read,
            "fetch()",
          )?;
          fs.open_async(real, OpenOptions::read()).await
        }
        result => result,
      }
      .map_err(|err| super::FetchError::FileFetch(url_string, err))?;
      let resource = Rc::new(FileResource::new(file, "".to_owned()));
      let body = BoxBody::new(ResourceToBodyAdapter::new(resource));
      let response = http::Response::new(body);
      Ok(response)
    }
    .or_cancel(&cancel_handle)
    .boxed_local();

    (response_fut, Some(cancel_handle))
  }
}
