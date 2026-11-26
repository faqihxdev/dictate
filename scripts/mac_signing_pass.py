"""Prints the Mac signing keychain password, creating and storing it on first use."""

import secrets
import sys

import keyring

SERVICE, USER = "Dictate", "mac-signing-keychain"
password = keyring.get_password(SERVICE, USER)
if password is None:
    password = secrets.token_urlsafe(24)
    keyring.set_password(SERVICE, USER, password)
sys.stdout.write(password + "\n")
