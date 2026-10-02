#!/usr/bin/env python3
"""Compatibility entry point; all issuance uses acme_provider."""
from acme_provider import *  # noqa: F403
if __name__ == "__main__":
    main()
