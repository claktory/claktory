#ifndef RUNNER_ORG_IDENTITIES_CHANNEL_H_
#define RUNNER_ORG_IDENTITIES_CHANNEL_H_

#include <flutter/binary_messenger.h>
#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>

#include <memory>

// factory/org-identities, the Mac's and the iPhone's OrgIdentities.swift's
// counterpart: the organizations this PC joined, kept as org_identity_files.h
// says. put ({name, bytes}), get ({name}) → the bytes or null, delete
// ({name}). Fails with "unreadable" for an entry that can't be opened, and
// "failed" otherwise, with words saying why.
class OrgIdentitiesChannel {
 public:
  explicit OrgIdentitiesChannel(flutter::BinaryMessenger* messenger);
  ~OrgIdentitiesChannel();

 private:
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
};

#endif  // RUNNER_ORG_IDENTITIES_CHANNEL_H_
